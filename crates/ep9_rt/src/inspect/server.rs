//! The endpoint: threads of its own, because the event loop stands still in a pause.
//!
//! ```text
//!  accept ──► one thread per connection: HTTP head (8 KiB, 5 s) ─► guard ─► /json: an answer, the end
//!                                              │ a session, one at a time
//!                                              ▼
//!                      this thread reads ──► Inbox ──► isolate thread      writer thread ◄── Outbox
//! ```
//!
//! No text of a client is read here but its frames; `ep9_inspector` has the rules.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ep9_http::{Conn, Event, Limits};
use ep9_inspector::guard::{self, Id, Refused, Route, Target};
use ep9_inspector::ws::{self, Decoder, Message};

/// A client has this time for its HTTP head.
const HEAD_TIME: Duration = Duration::from_secs(5);
const MAX_HEAD: usize = 8 << 10;
/// It has this time to take what is there for it when the session ends.
const CLOSE_TIME: Duration = Duration::from_millis(500);
/// Connections with no session that are open at one time.
const MAX_VISITORS: usize = 32;
/// The bytes that wait for a client that does not read; with more the session ends.
const MAX_UNSENT: usize = 256 << 20;
/// The bytes that wait for the isolate; with more the endpoint stops reading.
const MAX_UNSERVED: usize = 64 << 20;

/// What the client did.
pub(super) enum Item {
    /// It connected; its answers go here.
    Attach(Outbox),
    /// It sent a text.
    Text(String),
    /// It is gone.
    Detach,
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    bytes: usize,
}

/// The items for the isolate thread.
pub(super) struct Inbox {
    queue: Mutex<Queue>,
    changed: Condvar,
    /// Tells the isolate thread that there is an item: in a running program and in an idle one.
    ring: Box<dyn Fn() + Send + Sync>,
}

impl Inbox {
    pub(super) fn new(ring: Box<dyn Fn() + Send + Sync>) -> Inbox {
        Inbox {
            queue: Mutex::default(),
            changed: Condvar::new(),
            ring,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, item: Item) {
        let mut q = self.lock();
        if let Item::Text(text) = &item {
            while q.bytes > MAX_UNSERVED {
                q = self.changed.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
            q.bytes += text.len();
        }
        q.items.push_back(item);
        drop(q);
        (self.ring)();
        self.changed.notify_all();
    }

    pub(super) fn pop(&self) -> Option<Item> {
        let mut q = self.lock();
        let item = q.items.pop_front()?;
        if let Item::Text(text) = &item {
            q.bytes -= text.len();
            self.changed.notify_all();
        }
        Some(item)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.lock().items.is_empty()
    }

    /// Waits for an item, at most `time`.
    pub(super) fn wait(&self, time: Duration) {
        let q = self.lock();
        let _ = self
            .changed
            .wait_timeout_while(q, time, |q| q.items.is_empty());
    }
}

/// The way to a client.
#[derive(Clone)]
pub(super) struct Outbox {
    frames: Sender<Vec<u8>>,
    unsent: Arc<AtomicUsize>,
    socket: Arc<TcpStream>,
}

impl Outbox {
    /// Sends a text, in order, and does not wait.
    pub(super) fn text(&self, text: &str) {
        self.frame(ws::text(text));
    }

    fn frame(&self, bytes: Vec<u8>) {
        if self.unsent.fetch_add(bytes.len(), Ordering::Relaxed) > MAX_UNSENT {
            let _ = self.socket.shutdown(Shutdown::Both);
        }
        let _ = self.frames.send(bytes);
    }
}

/// Writes the frames of a session, up to a close frame.
fn write_frames(mut socket: &TcpStream, frames: &Receiver<Vec<u8>>, unsent: &AtomicUsize) {
    for bytes in frames {
        if socket.write_all(&bytes).is_err() || ws::is_close(&bytes) {
            break;
        }
        unsent.fetch_sub(bytes.len(), Ordering::Relaxed);
    }
    let _ = socket.shutdown(Shutdown::Both);
}

/// What `/json` says of the program.
pub(super) struct Program {
    pub(super) id: Id,
    pub(super) title: String,
    pub(super) url: String,
}

/// The endpoint. It listens as long as the process, or until it is dropped.
pub(super) struct Server {
    address: SocketAddr,
    end: Arc<AtomicBool>,
}

/// What the threads of the endpoint share.
struct Common {
    program: Program,
    inbox: Arc<Inbox>,
    /// A session is on.
    busy: AtomicBool,
    visitors: AtomicUsize,
}

impl Server {
    /// Listens on `port` of 127.0.0.1: only programs of this machine reach it.
    pub(super) fn start(port: u16, program: Program, inbox: Arc<Inbox>) -> std::io::Result<Server> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let address = listener.local_addr()?;
        let end = Arc::new(AtomicBool::new(false));
        let common = Arc::new(Common {
            program,
            inbox,
            busy: AtomicBool::new(false),
            visitors: AtomicUsize::new(0),
        });
        let ended = Arc::clone(&end);
        thread("ep9rt-inspect", move || accept(&listener, &common, &ended))?;
        Ok(Server { address, end })
    }

    pub(super) fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.end.store(true, Ordering::Release);
        // The accept thread sees it at its next connection: this one.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(200));
    }
}

fn thread(name: &str, body: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    let thread = std::thread::Builder::new().name(name.to_owned());
    thread.stack_size(1 << 20).spawn(body).map(|_| ())
}

fn accept(listener: &TcpListener, common: &Arc<Common>, end: &AtomicBool) {
    loop {
        let connection = listener.accept();
        if end.load(Ordering::Acquire) {
            return;
        }
        let Ok((socket, _)) = connection else {
            // Out of file handles, or a client that left at once.
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        if common.visitors.fetch_add(1, Ordering::AcqRel) >= MAX_VISITORS {
            common.visitors.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let shared = Arc::clone(common);
        let serve = move || {
            let session = visit(&socket, &shared);
            shared.visitors.fetch_sub(1, Ordering::AcqRel);
            if let Some(rest) = session {
                read_session(&socket, &shared, &rest);
                shared.busy.store(false, Ordering::Release);
            }
        };
        if thread("ep9rt-inspect-io", serve).is_err() {
            common.visitors.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// The HTTP part of a connection. A session: the bytes that came after its head.
fn visit(mut socket: &TcpStream, common: &Common) -> Option<Vec<u8>> {
    let end = Instant::now() + HEAD_TIME;
    let mut conn = Conn::new(Limits {
        max_head: MAX_HEAD,
        max_body: 0,
        ..Limits::default()
    });
    let mut buffer = [0; 4096];
    let mut all: Vec<u8> = Vec::new();
    let head = loop {
        let left = end.checked_duration_since(Instant::now())?;
        socket.set_read_timeout(Some(left)).ok()?;
        let n = socket.read(&mut buffer).ok().filter(|&n| n > 0)?;
        let bytes = buffer.get(..n)?;
        all.extend_from_slice(bytes);
        match conn.feed(bytes) {
            Event::NeedMore => {}
            Event::Head(head) => break head,
            Event::Reject(r) => {
                let text = "This is no HTTP request that the debugger takes";
                refuse(
                    socket,
                    Refused {
                        status: r.code(),
                        text,
                    },
                );
                return None;
            }
            _ => return None,
        }
    };
    let text = |span| std::str::from_utf8(conn.bytes(span)).ok();
    let headers: Vec<(&str, &[u8])> = (0..head.header_count)
        .filter_map(|i| conn.header(i))
        .filter_map(|(name, value)| Some((std::str::from_utf8(name).ok()?, value)))
        .collect::<Vec<_>>();
    let request = guard::Head {
        method: text(head.method_span)?,
        target: text(head.target)?,
        headers: &headers,
    };
    match guard::route(&request, &common.program.id) {
        Err(refused) => refuse(socket, refused),
        Ok(Route::Version) => {
            let browser = concat!("ep9/", env!("CARGO_PKG_VERSION"));
            answer(socket, 200, "application/json", &guard::version(browser));
        }
        Ok(Route::Targets) => {
            let host = headers.iter().find(|h| h.0.eq_ignore_ascii_case("host"));
            let host = host.and_then(|h| std::str::from_utf8(h.1).ok());
            let body = guard::targets(&Target {
                id: &common.program.id,
                address: host.unwrap_or_default().trim(),
                title: &common.program.title,
                url: &common.program.url,
            });
            answer(socket, 200, "application/json", &body);
        }
        Ok(Route::Session { accept }) => {
            if common.busy.swap(true, Ordering::AcqRel) {
                refuse(socket, guard::BUSY);
                return None;
            }
            let head_size = head.raw.end as usize;
            let answer = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            if socket.set_read_timeout(None).is_err()
                || socket.write_all(answer.as_bytes()).is_err()
            {
                common.busy.store(false, Ordering::Release);
                return None;
            }
            all.drain(..head_size.min(all.len()));
            return Some(all);
        }
    }
    None
}

fn refuse(socket: &TcpStream, r: Refused) {
    answer(socket, r.status, "text/plain", r.text);
}

/// Sends an answer and ends the connection.
fn answer(mut socket: &TcpStream, status: u16, kind: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    };
    let text = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}; charset=UTF-8\r\n\
         Cache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if socket.write_all(text.as_bytes()).is_err() || socket.shutdown(Shutdown::Write).is_err() {
        return;
    }
    // A close with bytes that nobody read would take the answer away from the client.
    let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
    let mut rest = [0; 4096];
    for _ in 0..16 {
        if !matches!(socket.read(&mut rest), Ok(n) if n > 0) {
            break;
        }
    }
}

/// A session, until the client is gone.
fn read_session(mut socket: &TcpStream, common: &Common, rest: &[u8]) {
    let _ = socket.set_nodelay(true);
    let (Ok(to_write), Ok(to_end)) = (socket.try_clone(), socket.try_clone()) else {
        return;
    };
    let (frames, queue) = channel::<Vec<u8>>();
    let unsent = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&unsent);
    let (written, all_written) = channel::<()>();
    let write = move || {
        write_frames(&to_write, &queue, &count);
        drop(written);
    };
    if thread("ep9rt-inspect-out", write).is_err() {
        return;
    }
    let out = Outbox {
        frames,
        unsent,
        socket: Arc::new(to_end),
    };
    common.inbox.push(Item::Attach(out.clone()));
    let mut decoder = Decoder::default();
    decoder.feed(rest);
    let mut buffer = vec![0; 64 << 10];
    let code = 'session: loop {
        loop {
            match decoder.next_message() {
                Ok(Some(Message::Text(text))) => common.inbox.push(Item::Text(text)),
                Ok(Some(Message::Ping(payload))) => out.frame(ws::pong(&payload)),
                Ok(Some(Message::Close(code))) => break 'session code.unwrap_or(1000),
                Err(fault) => break 'session fault.0,
                Ok(None) => break,
            }
        }
        match socket.read(&mut buffer) {
            Ok(n) if n > 0 => decoder.feed(buffer.get(..n).unwrap_or_default()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            _ => break 1000,
        }
    };
    // A program that ended waits for `Detach` only, and its exit would take the close frame away.
    out.frame(ws::close(code));
    let _ = all_written.recv_timeout(CLOSE_TIME);
    let _ = socket.shutdown(Shutdown::Both);
    common.inbox.push(Item::Detach);
}

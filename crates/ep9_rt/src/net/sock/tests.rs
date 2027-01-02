//! The sockets of `node:net` with no VM: the real reactor and loopback sockets. The time guard, the loop and the
//! clients are those of [`super::super::tests`].
//!
//! | Test | What |
//! |---|---|
//! | `bytes_go_both_ways_and_the_ends_are_heard` | connect, accept, write, read, the end of each side, the counts, the close |
//! | `a_write_that_waits_ends_once_and_in_order` | more than the system takes: parts of the caller, parts that stay in its buffer, copies |
//! | `full_runs_of_small_parts_go_out_one_for_each_turn` | [`More::NextTurn`] |
//! | `a_full_run_that_the_system_takes_ends_the_turn_too` | the same, on a socket with room |
//! | `what_keeps_the_loop_alive` | an `unref` listener, a socket that does not read, a request with no reference |
//! | `an_id_is_free_after_its_close_was_heard` | the slot of a closed socket |
//! | `a_server_that_thinks_takes_no_more` | TLS: the bytes that come before the program has answered a ClientHello |

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::super::tests::{Guard, guard, lo, new_loop};
use super::*;
use crate::loop_::{Loop, RunMode, Stop, Turn, TurnHost};

type OnEvent = Box<dyn FnMut(&Loop, u32, &SockEvent)>;

/// Gives each event of a socket to `on_event`, and keeps the count of the events of each turn.
struct Host {
    lp: Rc<Loop>,
    guard: Guard,
    on_event: OnEvent,
    closed: Vec<u32>,
    /// The ids of the turns, and how many events each had.
    turns: Vec<(u32, usize)>,
}

fn host(lp: &Rc<Loop>, what: &'static str, on_event: OnEvent) -> Host {
    Host {
        lp: Rc::clone(lp),
        guard: guard(lp, what),
        on_event,
        closed: Vec::new(),
        turns: Vec::new(),
    }
}

impl TurnHost for Host {
    fn run_task(&mut self, task: Task) -> Turn {
        match task {
            Task::Net(id) => {
                let mut pass = Pass::default();
                let mut events = 0;
                while let Some(e) = self.lp.sock_next(id, &mut pass) {
                    events += 1;
                    (self.on_event)(&self.lp, id, &e);
                }
                self.turns.push((id, events));
            }
            Task::NetClosed(id) => {
                self.closed.push(id);
                self.lp.socks(|net| net.sock_forget(id));
            }
            other => panic!("{other:?}"),
        }
        Turn::Continue
    }

    fn terminated(&mut self) -> bool {
        self.guard.fired()
    }
}

fn run(h: &mut Host) {
    let lp = Rc::clone(&h.lp);
    let stop = lp.run(h, RunMode::Default);
    assert!(matches!(stop, Stop::Done), "{stop:?}");
}

/// A listener and a socket that connects to it.
fn two(lp: &Loop) -> (u32, u32) {
    let door = lp.sock_new(SockKind::Tcp);
    lp.socks(|net| net.sock_bind(door, &lo(), BindFlags::default()))
        .unwrap();
    lp.socks_at(|net, rt| net.sock_listen(door, 16, rt))
        .unwrap();
    let addr = lp.socks(|net| net.sock_local(door)).unwrap();
    let client = lp.sock_new(SockKind::Tcp);
    lp.socks_at(|net, rt| net.sock_connect(client, &addr, rt))
        .unwrap();
    (door, client)
}

fn send(lp: &Loop, id: u32, bytes: &[u8], view: Option<u32>, more: More) -> Wrote {
    lp.sock_write_with(id, |net, rt| {
        net.sock_send_part(id, bytes, (view, more), rt)
    })
}

#[test]
fn bytes_go_both_ways_and_the_ends_are_heard() {
    let lp = new_loop();
    let (door, client) = two(&lp);
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let out = Rc::clone(&log);
    let mut h = host(
        &lp,
        "bytes_go_both_ways",
        Box::new(move |lp, id, e| {
            let who = if id == client { "client" } else { "server" };
            match e {
                SockEvent::Connected(r) => {
                    assert!(r.is_ok());
                    assert!(matches!(send(lp, id, b"hello", None, More::No), Wrote::All));
                    lp.sock_read_start(id, false).unwrap();
                    lp.socks(|net| net.sock_shutdown(id)).unwrap();
                }
                SockEvent::Accepted(r) => {
                    let new = *r.as_ref().unwrap();
                    lp.sock_close(id);
                    lp.sock_read_start(new, false).unwrap();
                    return out.borrow_mut().push("accepted".into());
                }
                SockEvent::Read(n) => {
                    let text = lp.socks(|net| net.sock_bytes(*n).to_ascii_uppercase());
                    out.borrow_mut()
                        .push(format!("{who} {}", String::from_utf8_lossy(&text)));
                    if id != client {
                        assert!(matches!(send(lp, id, &text, None, More::No), Wrote::All));
                    }
                    return;
                }
                SockEvent::Eof => {
                    if id == client {
                        assert_eq!(lp.socks(|net| net.sock_counts(id)), (5, 5, 0));
                        lp.sock_close(id);
                    } else {
                        lp.socks(|net| net.sock_shutdown(id)).unwrap();
                    }
                }
                SockEvent::Shut(r) => {
                    assert!(r.is_ok());
                    if id != client {
                        lp.sock_close(id);
                    }
                }
                e => panic!("{e:?}"),
            }
            let name = format!("{e:?}");
            let name = name.split('(').next().unwrap_or_default().to_string();
            out.borrow_mut().push(format!("{who} {name}"));
        }),
    );
    run(&mut h);
    let mut log = log.borrow().clone();
    log.sort();
    let want = [
        "accepted",
        "client Connected",
        "client Eof",
        "client HELLO",
        "client Shut",
        "server Eof",
        "server HELLO",
        "server Shut",
    ];
    assert_eq!(log, want);
    assert_eq!(h.closed.len(), 3);
    assert!(h.closed.contains(&door));
}

#[test]
fn a_write_that_waits_ends_once_and_in_order() {
    const BIG: usize = 2 << 20;
    let lp = new_loop();
    let (door, client) = two(&lp);
    // (each byte says where it is)
    let bytes: Rc<Vec<u8>> = Rc::new((0..BIG).map(|i| (i % 251) as u8).collect());
    let got: Rc<RefCell<Vec<u8>>> = Rc::default();
    let ends: Rc<RefCell<Vec<&str>>> = Rc::default();
    let before = Rc::new(RefCell::new(1));
    let (all, to, log) = (Rc::clone(&bytes), Rc::clone(&got), Rc::clone(&ends));
    let full = Rc::clone(&before);
    let mut h = host(
        &lp,
        "a_write_that_waits",
        Box::new(move |lp, id, e| match e {
            SockEvent::Connected(_) => {
                // (Windows takes a write of any size as long as none waits)
                while matches!(send(lp, id, &all, None, More::No), Wrote::All) {
                    *full.borrow_mut() += 1;
                }
                let had = *full.borrow();
                // One write in 3 parts: a copy, one that stays with the caller, one that is given away. Then a second
                // write, one of no bytes, and the end.
                let first = send(lp, id, &all, None, More::Yes);
                let second = send(lp, id, &all, Some(3), More::Yes);
                let third = lp.sock_write_with(id, |net, rt| {
                    net.sock_send(id, b"third".to_vec().into(), More::No, rt)
                });
                for w in [&first, &second, &third] {
                    assert!(matches!(w, Wrote::Waits), "{w:?}");
                }
                assert!(matches!(
                    send(lp, id, b"fourth", None, More::No),
                    Wrote::Waits
                ));
                assert!(matches!(send(lp, id, b"", None, More::No), Wrote::Waits));
                lp.socks(|net| net.sock_shutdown(id)).unwrap();
                let (_, written, waits) = lp.socks(|net| net.sock_counts(id));
                assert_eq!(written, ((had + 2) * BIG + 11) as u64);
                assert!(waits > 2 * BIG + 11 && waits <= 3 * BIG + 11, "{waits}");
            }
            SockEvent::Writable(view) => {
                assert_eq!((id, *view), (client, 3));
                lp.socks(|net| net.sock_send_held(id, &all));
            }
            SockEvent::Written(r) => {
                assert!(r.is_ok());
                log.borrow_mut().push("written");
            }
            SockEvent::Shut(r) => {
                assert!(r.is_ok());
                log.borrow_mut().push("shut");
                assert_eq!(lp.socks(|net| net.sock_counts(id)).2, 0);
                lp.sock_close(id);
            }
            SockEvent::Accepted(r) => {
                lp.sock_close(id);
                lp.sock_read_start(*r.as_ref().unwrap(), false).unwrap();
            }
            SockEvent::Read(n) => {
                lp.socks(|net| to.borrow_mut().extend_from_slice(net.sock_bytes(*n)))
            }
            SockEvent::Eof => lp.sock_close(id),
            e => panic!("{e:?}"),
        }),
    );
    run(&mut h);
    let want = ["written", "written", "written", "written", "shut"];
    assert_eq!(*ends.borrow(), want);
    let got = got.borrow();
    let all = *before.borrow() + 2;
    assert_eq!(got.len(), all * BIG + 11);
    assert!(got[..all * BIG].chunks(BIG).all(|part| part == &bytes[..]));
    assert_eq!(&got[all * BIG..], b"thirdfourth");
    assert!(h.closed.contains(&door));
}

#[test]
fn full_runs_of_small_parts_go_out_one_for_each_turn() {
    let lp = new_loop();
    let (_, client) = two(&lp);
    let turn: Rc<RefCell<HashMap<u32, usize>>> = Rc::default();
    let seen = Rc::clone(&turn);
    let mut h = host(
        &lp,
        "full_runs",
        Box::new(move |lp, id, e| match e {
            SockEvent::Connected(_) => {
                // (the system is full, then 5 runs wait)
                while matches!(send(lp, id, &[0; 1 << 16], None, More::No), Wrote::All) {}
                for i in 0..5 {
                    let more = if i < 4 { More::NextTurn } else { More::No };
                    assert!(matches!(send(lp, id, b"run", None, more), Wrote::Waits));
                }
            }
            SockEvent::Written(_) => {
                let ends = {
                    let mut m = seen.borrow_mut();
                    let n = m.entry(id).or_default();
                    *n += 1;
                    *n
                };
                if ends == 2 {
                    lp.sock_close(id);
                }
            }
            SockEvent::Accepted(r) => {
                lp.sock_close(id);
                lp.sock_read_start(*r.as_ref().unwrap(), false).unwrap();
            }
            SockEvent::Read(_) => {}
            SockEvent::Eof => lp.sock_close(id),
            e => panic!("{e:?}"),
        }),
    );
    run(&mut h);
    assert_eq!(turn.borrow().get(&client), Some(&2));
    // The turn with the end of the first write sends run 1 too. Runs 2 to 4 have a turn with no event each, and the
    // last turn has the end of the second write.
    let quiet = h
        .turns
        .iter()
        .filter(|&&(id, events)| id == client && events == 0)
        .count();
    assert!(quiet >= 3, "{:?}", h.turns);
}

#[test]
fn a_full_run_that_the_system_takes_ends_the_turn_too() {
    let lp = new_loop();
    let (_, client) = two(&lp);
    let ends = Rc::new(RefCell::new(0));
    let n = Rc::clone(&ends);
    let mut h = host(
        &lp,
        "a_full_run",
        Box::new(move |lp, id, e| match e {
            SockEvent::Connected(_) => {
                for more in [More::NextTurn, More::NextTurn, More::No] {
                    assert!(matches!(send(lp, id, b"run", None, more), Wrote::Waits));
                }
                // (the first run went out in the call)
                assert_eq!(lp.socks(|net| net.sock_counts(id)), (0, 9, 6));
            }
            SockEvent::Written(r) => {
                assert!(r.is_ok());
                *n.borrow_mut() += 1;
                lp.sock_close(id);
            }
            SockEvent::Accepted(r) => {
                lp.sock_close(id);
                lp.sock_read_start(*r.as_ref().unwrap(), false).unwrap();
            }
            SockEvent::Read(_) => {}
            SockEvent::Eof => lp.sock_close(id),
            e => panic!("{e:?}"),
        }),
    );
    run(&mut h);
    assert_eq!(*ends.borrow(), 1);
    let turns = h.turns.iter().filter(|t| t.0 == client).count();
    assert!(turns >= 3, "{:?}", h.turns);
}

#[test]
fn what_keeps_the_loop_alive() {
    // A listener with no reference: the loop has nothing to wait for.
    let lp = new_loop();
    let door = lp.sock_new(SockKind::Tcp);
    lp.socks(|net| net.sock_bind(door, &lo(), BindFlags::default()))
        .unwrap();
    lp.socks_at(|net, rt| net.sock_listen(door, 1, rt)).unwrap();
    assert_eq!(lp.socks(|net| net.holding()), 1);
    lp.socks(|net| net.sock_set_ref(door, false));
    assert_eq!(lp.socks(|net| net.holding()), 0);
    assert!(!lp.socks(|net| net.sock_has_ref(door)));
    let addr = lp.socks(|net| net.sock_local(door)).unwrap();
    // A connect is a request: it holds the loop with no reference too, until its end is heard.
    let client = lp.sock_new(SockKind::Tcp);
    lp.socks_at(|net, rt| net.sock_connect(client, &addr, rt))
        .unwrap();
    lp.socks(|net| net.sock_set_ref(client, false));
    assert_eq!(lp.socks(|net| net.holding()), 1);
    let ends = Rc::new(RefCell::new(0));
    let n = Rc::clone(&ends);
    let mut h = host(
        &lp,
        "what_keeps_the_loop_alive",
        Box::new(move |_, id, e| {
            if id == client {
                assert!(matches!(e, SockEvent::Connected(Ok(()))));
                *n.borrow_mut() += 1;
            }
        }),
    );
    run(&mut h);
    assert_eq!(*ends.borrow(), 1);
    // A connected socket that does not read holds nothing; one that reads does.
    lp.socks(|net| net.sock_set_ref(client, true));
    assert_eq!(lp.socks(|net| net.holding()), 0);
    lp.sock_read_start(client, false).unwrap();
    assert_eq!(lp.socks(|net| net.holding()), 1);
    lp.socks(|net| net.sock_read_stop(client));
    assert_eq!(lp.socks(|net| net.holding()), 0);
}

#[test]
fn an_id_is_free_after_its_close_was_heard() {
    let lp = new_loop();
    let a = lp.sock_new(SockKind::Tcp);
    lp.sock_close(a);
    let b = lp.sock_new(SockKind::Tcp);
    assert_ne!(a, b, "the close of `a` was not heard yet");
    lp.sock_close(b);
    let mut h = host(&lp, "an_id_is_free", Box::new(|_, _, e| panic!("{e:?}")));
    run(&mut h);
    // (the last one closed is the first one heard, as in libuv)
    assert_eq!(h.closed, [b, a]);
    let c = lp.sock_new(SockKind::Tcp);
    assert!([a, b].contains(&c), "{c}");
    // A call on a socket with no descriptor is an error, not a panic.
    assert!(lp.socks(|net| net.sock_local(c)).is_err());
    assert!(matches!(
        send(&lp, c, b"x", None, More::No),
        Wrote::Failed(_)
    ));
}

/// A client may send as much as it likes behind its ClientHello, while `SNICallback` of the server waits for a file. The
/// server takes a part of it, and the system keeps the rest.
#[test]
fn a_server_that_thinks_takes_no_more() {
    use ep9_tls::{Answer, ClientOpts, Event, Sealed, Sink, Spec, TlsEngine};
    const BIG: usize = 32 << 20;
    let mut hello = Sealed::default();
    let mut sink = Sink {
        plain: &mut Vec::new(),
        out: &mut hello,
        events: &mut VecDeque::new(),
    };
    let context = ep9_tls::Context::new(Spec::default());
    TlsEngine::client().start(&context, ClientOpts::default(), &mut sink);
    let bytes = Rc::new([hello.filled(), &vec![b'x'; BIG]].concat());

    let lp = new_loop();
    let (_, client) = two(&lp);
    let server: Rc<Cell<u32>> = Rc::default();
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let (to, out) = (Rc::clone(&server), Rc::clone(&log));
    let mut h = host(
        &lp,
        "a_server_that_thinks",
        Box::new(move |lp, id, e| match e {
            SockEvent::Connected(_) => {
                // (Windows takes all of a large write at once, and keeps what the server does not read)
                match send(lp, id, &bytes, None, More::No) {
                    Wrote::Failed(e) => panic!("{e}"),
                    Wrote::All if !cfg!(windows) => panic!("the system took all of it"),
                    Wrote::All | Wrote::Waits => {}
                }
            }
            SockEvent::Accepted(r) => {
                lp.sock_close(id);
                let new = *r.as_ref().unwrap();
                to.set(new);
                let setup = Setup::new(ep9_tls::Context::new(Spec::default()));
                lp.socks(|net| net.sock_secure(new, (TlsEngine::server(), setup), false))
                    .unwrap();
                lp.sock_read_start(new, false).unwrap();
            }
            SockEvent::Tls(event) => {
                if let Some(Event::Failed(_)) = &**event {
                    lp.sock_close(id);
                }
                let name = format!("{event:?}");
                let name = name.split(['(', ' ', ')']).nth(1).unwrap_or_default();
                out.borrow_mut().push(name.to_owned());
            }
            // (the server has gone)
            SockEvent::Written(_) => lp.sock_close(id),
            e => panic!("{e:?}"),
        }),
    );
    let (mut last, mut same) = ((0, 0), 0);
    while same < 500 {
        lp.run(&mut h, RunMode::NoWait);
        let id = server.get();
        let held = lp.socks(|net| net.sock_look(id, |e, _| e.rest().len()));
        let now = (held.unwrap_or(0), lp.socks(|net| net.sock_counts(client)).2);
        assert!(now.0 <= 2 << 16, "{now:?}");
        same = if now == last && now.0 > 0 {
            same + 1
        } else {
            0
        };
        last = now;
    }
    assert!(cfg!(windows) || last.1 > 0, "the client has sent all");
    assert_eq!(*log.borrow(), ["Hello"]);
    lp.socks(|net| {
        net.sock_engine(server.get(), |engine, s, sink| {
            let a = Answer {
                first: &s.context,
                context: &s.context,
                protocol: None,
                session: None,
                keeps_sessions: false,
                ocsp: None,
                asks_cert: false,
                needs_cert: false,
                wants_keylog: false,
            };
            engine.answer(a, sink);
        })
    });
    run(&mut h);
    assert_eq!(*log.borrow(), ["Hello", "Failed"]);
}

/// `destroySSL` of a connection that is read: the read fails, so the program closes the socket. (node 24.22.1 ends with a failed
/// assertion there, so no program can compare it.)
#[test]
fn a_connection_that_the_program_let_go() {
    let lp = new_loop();
    let (_, client) = two(&lp);
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let out = Rc::clone(&log);
    let mut h = host(
        &lp,
        "a_connection_that_the_program_let_go",
        Box::new(move |lp, id, e| match e {
            SockEvent::Connected(_) => {}
            SockEvent::Accepted(r) => {
                lp.sock_close(id);
                let new = *r.as_ref().unwrap();
                let setup = Setup::new(ep9_tls::Context::new(ep9_tls::Spec::default()));
                let engine = ep9_tls::TlsEngine::server();
                lp.socks(|net| net.sock_secure(new, (engine, setup), false))
                    .unwrap();
                lp.sock_read_start(new, false).unwrap();
                lp.socks(|net| net.sock_end_tls(new));
            }
            SockEvent::ReadFailed(e) => {
                let again = lp.sock_read_start(id, false).unwrap_err();
                let codes = [e.raw_os_error(), again.raw_os_error()];
                out.borrow_mut()
                    .push(format!("{}", codes == [super::invalid().raw_os_error(); 2]));
                lp.sock_close(id);
                lp.sock_close(client);
            }
            e => panic!("{e:?}"),
        }),
    );
    run(&mut h);
    assert_eq!(*log.borrow(), ["true"]);
}

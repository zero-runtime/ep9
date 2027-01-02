// Copyright (c) the c-ares project and its contributors (MIT: THIRD-PARTY-LICENSE, "c-ares").
//
// Ported for ep9 from c-ares src/lib/{ares_process,ares_send,ares_metrics,ares_gethostbyaddr,ares_update_servers}.c (1.34.9, in Node.js v24.22.1).

//! The questions of `node:dns` to name servers. Rust only: the JS side (`node/dns/`) knows a channel (one for each
//! `Resolver`) and a question by their ids.
//!
//! ```text
//!  a question ─► `hosts` (an address only) ─► its names
//!            └─► the server with the fewest failures ─► UDP, one socket for all open questions of a server
//!                  an answer that was cut ─► the same question over TCP
//!                  no answer in time, a broken answer, no server at the port ─► the next server,
//!                                         until each was asked `tries` times
//!  the end of a question ─► `Net::dns_take` has it, and Task::Completion runs in the turn of this POLL
//! ```
//!
//! A channel is a slot of the table of the sockets: a socket or a timer that tokio woke brings it to
//! [`Net::serve_dns`]. Its sockets are open only while questions are. An open question is an operation of the loop,
//! so it keeps the process alive.
//!
//! The steps, the times and the codes are those of c-ares 1.34 (`ares_process.c`, `ares_send.c`, `ares_metrics.c`,
//! `ares_gethostbyaddr.c`) with the flags that node gives it: no options in a question (EDNS), no store of answers,
//! and SERVFAIL, NOTIMP and REFUSED are answers. An answer counts only on the socket of its question, which is
//! connected to the server, with the id and the question that were sent; the id is a random number, and the system
//! picks the port.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod config;
mod hosts;
pub(crate) mod message;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::io::{self, IoSlice};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket as StdUdp};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use ep9_os::socket::udp::{self as os, BindFlags};
use tokio::io::{AsyncRead, AsyncWrite, Interest, ReadBuf};
use tokio::net::{TcpSocket, TcpStream};
use tokio::time::Sleep;

pub(crate) use self::config::PORT;
use self::config::{Lookup, Settings};
use self::hosts::Hosts;
use self::message::{Kind, Message, Question, Rdata, Record};
use super::room::Room;
use super::udp::{Inbox, as_os};
use super::{Net, SCRATCH, Slot, Source, index};
use crate::loop_::{Rt, Task};

/// The time for an answer that no setting gives, in ms; the least time, and the most if no setting gives one.
const TIMEOUT: u64 = 2000;
const LEAST_TIMEOUT: u64 = 250;
const MOST_TIMEOUT: u64 = 5000;
/// Once a server has answered [`FEW`] questions, it gets this many times its mean time.
const MEAN_TIMES: u64 = 5;
const FEW: u64 = 3;
/// The most failures in a row that count.
const MOST_FAILURES: u32 = 16;
/// One of so many questions goes to a server that failed, too, once it was left alone for [`REST`].
const PROBE_CHANCE: u16 = 10;
const REST: Duration = Duration::from_millis(5000);
/// The most open questions of a channel: an id has 16 bits.
const MOST_OPEN: usize = 60_000;
/// The most datagrams of one socket in one pass.
const READS: u32 = 64;

/// Why a question has no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    NoData,
    FormErr,
    ServFail,
    NotFound,
    NotImp,
    Refused,
    BadName,
    BadResp,
    ConnRefused,
    Timeout,
    NoMem,
    Destruction,
    Cancelled,
    NoServer,
}

impl Status {
    /// Its name in node. (node has none for a channel with no server.)
    pub(crate) fn code(self) -> &'static str {
        match self {
            Status::NoData => "ENODATA",
            Status::FormErr => "EFORMERR",
            Status::ServFail => "ESERVFAIL",
            Status::NotFound => "ENOTFOUND",
            Status::NotImp => "ENOTIMP",
            Status::Refused => "EREFUSED",
            Status::BadName => "EBADNAME",
            Status::BadResp => "EBADRESP",
            Status::ConnRefused => "ECONNREFUSED",
            Status::Timeout => "ETIMEOUT",
            Status::NoMem => "ENOMEM",
            Status::Destruction => "EDESTRUCTION",
            Status::Cancelled => "ECANCELLED",
            Status::NoServer => "UNKNOWN_ARES_ERROR",
        }
    }
}

/// What a program sets for a channel, in ms; 0 or less: the system says it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Waits {
    pub(crate) timeout: i32,
    pub(crate) tries: i32,
    pub(crate) max_timeout: i32,
}

/// What a question asks for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Ask<'a> {
    Records(&'a str, Kind),
    /// The names of an address.
    Names(IpAddr),
}

/// An answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The name of the question, and the records.
    Records(String, Vec<Record>),
    Names(Vec<String>),
}

pub(super) type Outcome = Result<Answer, Status>;

/// The time of a server for its answers in one period (a minute, a day ..), and in the one before.
#[derive(Clone, Copy, Default)]
struct Period {
    at: u64,
    sum: u64,
    count: u64,
    before: (u64, u64, u64),
}

/// The lengths of the periods in seconds; the last one never ends.
const PERIODS: [u64; 5] = [60, 15 * 60, 60 * 60, 24 * 60 * 60, u64::MAX];

struct Server {
    addr: SocketAddr,
    /// In a row.
    failures: u32,
    /// The end of its rest after a failure.
    rested: Option<Instant>,
    /// A question for a test of this server is open.
    is_probed: bool,
    times: [Period; PERIODS.len()],
}

impl Server {
    fn new(addr: SocketAddr) -> Server {
        Server {
            addr,
            failures: 0,
            rested: None,
            is_probed: false,
            times: [Period::default(); PERIODS.len()],
        }
    }

    /// The better one of two servers has the smaller key.
    fn key(&self) -> (u32, Option<Instant>) {
        (self.failures, self.rested)
    }

    /// An answer came after `ms`. `now` is in seconds.
    fn record(&mut self, now: u64, ms: u64) {
        for (p, length) in self.times.iter_mut().zip(PERIODS) {
            let at = now / length;
            if p.at != at {
                *p = Period {
                    at,
                    before: (p.at, p.sum, p.count),
                    ..Period::default()
                };
            }
            p.sum += ms.max(1);
            p.count += 1;
        }
    }

    /// The time that it gets for an answer, in ms.
    fn timeout(&self, now: u64, set: u64, most: Option<u64>) -> u64 {
        let mean = self.times.iter().zip(PERIODS).find_map(|(p, length)| {
            let at = now / length;
            let (last, sum, count) = p.before;
            if p.at == at && p.count >= FEW {
                Some(p.sum / p.count)
            } else {
                (at > 0 && last == at - 1 && count >= FEW).then(|| sum / count)
            }
        });
        let set = match mean.map(|m| m * MEAN_TIMES) {
            Some(ms) if ms > 0 => ms,
            _ => set,
        };
        set.max(LEAST_TIMEOUT).min(most.unwrap_or(MOST_TIMEOUT))
    }
}

/// A question that is open.
struct Query {
    /// The operation of the loop; `None`: a test of a server.
    op: Option<u32>,
    /// An id of the wire is used again, this number is not.
    serial: u64,
    packet: Vec<u8>,
    question: Question,
    /// The address whose names are wanted, and how many of the lookups were tried.
    names_of: Option<(IpAddr, usize)>,
    use_tcp: bool,
    /// It goes to one server, and one time only.
    probe: Option<usize>,
    tries: usize,
    /// Why the last try failed.
    status: Option<Status>,
    /// The connection that it waits at.
    link: Option<u32>,
    sent: Instant,
    due: Option<Instant>,
}

type Connecting = Pin<Box<dyn Future<Output = io::Result<TcpStream>>>>;

enum Wire {
    Udp {
        inbox: Inbox,
        /// What the system had no room for.
        out: VecDeque<Vec<u8>>,
    },
    Tcp {
        connecting: Option<Connecting>,
        stream: Option<TcpStream>,
        out: Vec<u8>,
        sent: usize,
        input: Vec<u8>,
    },
}

/// A connection to a server.
struct Link {
    id: u32,
    server: usize,
    wire: Wire,
    /// The questions that wait at it.
    open: usize,
    /// A question got no answer here: new ones go elsewhere.
    is_old: bool,
}

/// The channel of one `Resolver`.
pub(super) struct Channel {
    pub(super) src: Source,
    options: Waits,
    settings: Settings,
    /// The servers are those of the system.
    is_default: bool,
    /// The last question did not end because no server was there.
    last_was_good: bool,
    local: (Option<Ipv4Addr>, Option<Ipv6Addr>),
    servers: Vec<Server>,
    links: Vec<Link>,
    next_link: u32,
    queries: BTreeMap<u16, Query>,
    next_serial: u64,
    /// The ends of the times of the open questions.
    dues: BTreeSet<(Instant, u16)>,
    /// Questions to send, each with a server if it must be that one.
    work: VecDeque<(u16, u64, Option<usize>)>,
    done: Vec<(u32, Outcome)>,
    timer: Option<Pin<Box<Sleep>>>,
    hosts: Option<Hosts>,
    /// Random bytes that nobody used yet.
    noise: Vec<u8>,
    born: Instant,
    rt: Option<Rt>,
}

/// What a pass of a link found.
enum Read {
    Nothing,
    /// The connection is broken.
    Broken(Status),
}

impl Channel {
    fn new(src: Source, options: Waits) -> Channel {
        let settings = Settings::read();
        Channel {
            src,
            options,
            servers: settings.servers.iter().copied().map(Server::new).collect(),
            settings,
            is_default: true,
            last_was_good: true,
            local: (None, None),
            links: Vec::new(),
            next_link: 0,
            queries: BTreeMap::new(),
            next_serial: 0,
            dues: BTreeSet::new(),
            work: VecDeque::new(),
            done: Vec::new(),
            timer: None,
            hosts: None,
            noise: Vec::new(),
            born: Instant::now(),
            rt: None,
        }
    }

    /// Seconds of a clock that only goes up, far from 0.
    fn seconds(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.born).as_secs() + 10 * 24 * 60 * 60
    }

    fn random(&mut self) -> u16 {
        if self.noise.len() < 2 {
            let mut fresh = [0; 64];
            // (a system with no random numbers: the time is better than one id for all)
            if ep9_os::random::fill(&mut fresh).is_err() {
                let t = self.born.elapsed().as_nanos().to_ne_bytes();
                for (to, from) in fresh.iter_mut().zip(t) {
                    *to = from;
                }
            }
            self.noise.extend(fresh);
        }
        let mut next = || self.noise.pop().unwrap_or(0);
        u16::from_ne_bytes([next(), next()])
    }

    /// `EnsureServers` of node: after a question that found no server at the one address of this machine, the
    /// settings of the system are read again: the machine can be on a net now.
    fn check_servers(&mut self) {
        if self.last_was_good || !self.is_default {
            return;
        }
        match self.servers.as_slice() {
            [] => return,
            [one] if one.addr.ip().is_loopback() => {}
            _ => {
                self.is_default = false;
                return;
            }
        }
        self.end_all(Status::Destruction);
        self.settings = Settings::read();
        self.servers = self
            .settings
            .servers
            .iter()
            .copied()
            .map(Server::new)
            .collect();
        self.last_was_good = true;
    }

    /// Starts the question `ask`, which is the operation `op` of the loop.
    fn ask(&mut self, op: u32, ask: Ask<'_>) {
        self.check_servers();
        match ask {
            // (RFC 7686: a name server must not see such a name)
            Ask::Records(name, _) if message::is_onion(name) => {
                self.finish(Some(op), Err(Status::NotFound));
            }
            Ask::Records(name, kind) => match message::question(name, kind) {
                Some(packet) => self.start(Some(op), packet, None),
                None => self.finish(Some(op), Err(Status::BadName)),
            },
            Ask::Names(ip) => self.next_lookup(op, ip, 0),
        }
        self.run();
    }

    /// The next place that can know the names of `ip`, after `tried` of them.
    fn next_lookup(&mut self, op: u32, ip: IpAddr, mut tried: usize) {
        while let Some(lookup) = self.settings.lookups.get(tried) {
            tried += 1;
            match lookup {
                Lookup::File => {
                    if let Some(names) = hosts::names(&mut self.hosts, ip) {
                        return self.finish(Some(op), Ok(Answer::Names(names)));
                    }
                }
                Lookup::Servers => {
                    if let Some(packet) = message::question(&name_of(ip), Kind::Ptr) {
                        return self.start(Some(op), packet, Some((ip, tried)));
                    }
                }
            }
        }
        self.finish(Some(op), Err(Status::NotFound));
    }

    /// Opens a question with the bytes `packet`.
    fn start(&mut self, op: Option<u32>, packet: Vec<u8>, names_of: Option<(IpAddr, usize)>) {
        let question = match message::question_of(&packet) {
            _ if self.servers.is_empty() => Err(Status::NoServer),
            _ if self.queries.len() >= MOST_OPEN => Err(Status::NoMem),
            Some(question) => Ok(question),
            None => Err(Status::BadName),
        };
        let question = match question {
            Ok(question) => question,
            Err(e) => return self.end(op, names_of, Err(e)),
        };
        self.open(op, packet, question, names_of, None);
    }

    fn open(
        &mut self,
        op: Option<u32>,
        mut packet: Vec<u8>,
        question: Question,
        names_of: Option<(IpAddr, usize)>,
        probe: Option<usize>,
    ) {
        let id = loop {
            let id = self.random();
            if !self.queries.contains_key(&id) {
                break id;
            }
        };
        message::set_id(&mut packet, id);
        self.next_serial += 1;
        let query = Query {
            op,
            serial: self.next_serial,
            packet,
            question,
            names_of,
            use_tcp: self.settings.use_tcp,
            probe,
            tries: 0,
            status: None,
            link: None,
            sent: Instant::now(),
            due: None,
        };
        self.work.push_back((id, query.serial, probe));
        self.queries.insert(id, query);
    }

    /// The end of a question of the program: the answer, or the next lookup for the names of an address.
    fn end(&mut self, op: Option<u32>, names_of: Option<(IpAddr, usize)>, r: Outcome) {
        let Some((op, (ip, tried))) = op.zip(names_of) else {
            return self.finish(op, r);
        };
        match r {
            Ok(Answer::Records(_, records)) => {
                let names = names_in(records);
                let r = match names.is_empty() {
                    true => Err(Status::NoData),
                    false => Ok(Answer::Names(names)),
                };
                self.finish(Some(op), r);
            }
            Err(Status::Cancelled | Status::Destruction) | Ok(Answer::Names(_)) => {
                self.finish(Some(op), r);
            }
            Err(_) => self.next_lookup(op, ip, tried),
        }
    }

    fn finish(&mut self, op: Option<u32>, r: Outcome) {
        if let Some(op) = op {
            self.last_was_good = !matches!(r, Err(Status::ConnRefused));
            self.done.push((op, r));
        }
    }

    /// Ends the open question `id`.
    fn end_query(&mut self, id: u16, r: Outcome) {
        self.detach(id);
        if let Some(q) = self.queries.remove(&id) {
            if let Some(s) = q.probe.and_then(|s| self.servers.get_mut(s)) {
                s.is_probed = false;
            }
            self.end(q.op, q.names_of, r);
        }
    }

    /// Ends all open questions.
    fn end_all(&mut self, status: Status) {
        let mut open: Vec<(u64, u16)> =
            self.queries.iter().map(|(id, q)| (q.serial, *id)).collect();
        open.sort_unstable();
        for (_, id) in open {
            self.end_query(id, Err(status));
        }
        self.links.clear();
        self.work.clear();
    }

    /// The question `id` waits at no connection any more.
    fn detach(&mut self, id: u16) {
        let Some(q) = self.queries.get_mut(&id) else {
            return;
        };
        if let Some(due) = q.due.take() {
            self.dues.remove(&(due, id));
        }
        if let Some(link) = q.link.take()
            && let Some(link) = self.links.iter_mut().find(|l| l.id == link)
        {
            link.open -= 1;
        }
    }

    /// The server `s` did not do its work.
    fn failed(&mut self, s: usize) {
        if let Some(server) = self.servers.get_mut(s) {
            server.failures = (server.failures + 1).min(MOST_FAILURES);
            server.rested = Some(Instant::now() + REST);
        }
    }

    /// A try of the question `id` failed: the next one, or its end.
    fn retry(&mut self, id: u16, status: Status) {
        self.detach(id);
        let most = self.servers.len() * usize::try_from(self.options.tries.max(1)).unwrap_or(1);
        let Some(q) = self.queries.get_mut(&id) else {
            return;
        };
        q.status = Some(status);
        q.tries += 1;
        if q.tries < most && q.probe.is_none() {
            self.work.push_back((id, q.serial, None));
        } else {
            self.end_query(id, Err(status));
        }
    }

    /// Sends all questions that are to be sent.
    fn run(&mut self) {
        while let Some((id, serial, server)) = self.work.pop_front() {
            if self.queries.get(&id).is_some_and(|q| q.serial == serial) {
                self.send(id, server);
            }
        }
        self.links.retain(|l| l.open > 0);
        self.set_timer();
    }

    /// The best server: the one that failed least. One by chance among the best with the option `rotate`.
    fn pick(&mut self) -> Option<usize> {
        if self.settings.rotate {
            let least = self.servers.iter().map(|s| s.failures).min()?;
            let best = |s: &Server| s.failures == least;
            let count = self.servers.iter().filter(|s| best(s)).count();
            let nth = usize::from(self.random()) % count.max(1);
            let mut all = self.servers.iter().enumerate().filter(|(_, s)| best(s));
            return all.nth(nth).map(|(i, _)| i);
        }
        let all = self.servers.iter().enumerate();
        all.min_by_key(|(i, s)| (s.key(), *i)).map(|(i, _)| i)
    }

    fn send(&mut self, id: u16, to: Option<usize>) {
        let Some(server) = to.or_else(|| self.pick()) else {
            return self.end_query(id, Err(Status::NoServer));
        };
        let Some(q) = self.queries.get(&id) else {
            return;
        };
        let (use_tcp, is_first) = (q.use_tcp, q.tries == 0 && to.is_none());
        let fits = |l: &Link| match l.wire {
            Wire::Tcp { .. } => use_tcp,
            Wire::Udp { .. } => !use_tcp && !l.is_old,
        };
        let known = self
            .links
            .iter()
            .position(|l| l.server == server && fits(l));
        let place = known.map_or_else(|| self.connect(server, use_tcp), Ok);
        let Some(place) = place.ok().filter(|p| *p < self.links.len()) else {
            self.failed(server);
            return self.retry(id, Status::ConnRefused);
        };
        let (Some(link), Some(q)) = (self.links.get_mut(place), self.queries.get_mut(&id)) else {
            return;
        };
        if link.write(&q.packet).is_err() {
            let link = link.id;
            self.broken(link, Status::ConnRefused);
            return self.retry(id, Status::ConnRefused);
        }
        link.open += 1;
        q.link = Some(link.id);
        let now = Instant::now();
        let wait = self.time_for(id, server, now);
        if let Some(q) = self.queries.get_mut(&id) {
            let due = now + Duration::from_millis(wait);
            q.sent = now;
            q.due = Some(due);
            self.dues.insert((due, id));
        }
        if is_first {
            self.probe(server, id, now);
        }
    }

    /// The time that the server `server` gets for the question `id`, in ms: twice as much in each round of all
    /// servers, and then less by chance, so that many machines do not ask again at one moment.
    fn time_for(&mut self, id: u16, server: usize, now: Instant) -> u64 {
        let positive = |n: i32| u64::try_from(n).ok().filter(|n| *n > 0);
        let set = positive(self.options.timeout)
            .or(self.settings.timeout.map(u64::from))
            .unwrap_or(TIMEOUT);
        let most = positive(self.options.max_timeout);
        let seconds = self.seconds(now);
        let Some(least) = self
            .servers
            .get(server)
            .map(|s| s.timeout(seconds, set, most))
        else {
            return set;
        };
        let tries = self.queries.get(&id).map_or(0, |q| q.tries);
        let rounds = u32::try_from(tries / self.servers.len().max(1)).unwrap_or(u32::MAX);
        if rounds == 0 {
            return least;
        }
        // (an hour is more than any server needs)
        let wait = least.saturating_mul(1 << rounds.min(20)).min(3_600_000);
        let wait = most.map_or(wait, |m| wait.min(m));
        let less = wait * u64::from(self.random()) / (2 * u64::from(u16::MAX));
        (wait - less).max(least)
    }

    /// Now and then a question goes to a server that failed, too: else nobody sees that it is back.
    fn probe(&mut self, asked: usize, id: u16, now: Instant) {
        if self.servers.iter().all(|s| s.failures == 0)
            || !self.random().is_multiple_of(PROBE_CHANCE)
        {
            return;
        }
        let is_due =
            |s: &Server| s.failures > 0 && !s.is_probed && s.rested.is_none_or(|end| end <= now);
        let all = self.servers.iter().enumerate();
        let all = all.filter(|(i, s)| *i != asked && is_due(s));
        let Some(server) = all.min_by_key(|(i, s)| (s.key(), *i)).map(|(i, _)| i) else {
            return;
        };
        let Some((packet, question)) = self
            .queries
            .get(&id)
            .map(|q| (q.packet.clone(), q.question.clone()))
        else {
            return;
        };
        if self.queries.len() < MOST_OPEN {
            if let Some(s) = self.servers.get_mut(server) {
                s.is_probed = true;
            }
            self.open(None, packet, question, None, Some(server));
        }
    }

    /// A new connection to the server `server`: its place among the links.
    fn connect(&mut self, server: usize, use_tcp: bool) -> io::Result<usize> {
        let none = || io::Error::from(io::ErrorKind::NotConnected);
        let to = self.servers.get(server).ok_or_else(none)?.addr;
        let local: Option<SocketAddr> = match to {
            SocketAddr::V4(_) => self.local.0.map(|ip| (ip, 0).into()),
            SocketAddr::V6(_) => self.local.1.map(|ip| (ip, 0).into()),
        };
        let wire = if use_tcp {
            let sock = match to {
                SocketAddr::V4(_) => TcpSocket::new_v4()?,
                SocketAddr::V6(_) => TcpSocket::new_v6()?,
            };
            if let Some(local) = local {
                sock.bind(local)?;
            }
            sock.set_nodelay(true)?;
            Wire::Tcp {
                connecting: Some(Box::pin(sock.connect(to))),
                stream: None,
                out: Vec::new(),
                sent: 0,
                input: Vec::new(),
            }
        } else {
            let sock: StdUdp = os::udp(to.is_ipv6())?.into();
            if let Some(local) = local {
                os::bind(as_os(&sock), &local, BindFlags::default())?;
            }
            os::connect(as_os(&sock), &to)?;
            let rt = self.rt.as_ref().ok_or_else(none)?;
            let _in = rt.enter();
            Wire::Udp {
                inbox: Inbox::new(sock)?,
                out: VecDeque::new(),
            }
        };
        self.next_link += 1;
        self.links.push(Link {
            id: self.next_link,
            server,
            wire,
            open: 0,
            is_old: false,
        });
        Ok(self.links.len() - 1)
    }

    /// The connection `link` is broken: its questions go to the next server.
    fn broken(&mut self, link: u32, status: Status) {
        let Some(at) = self.links.iter().position(|l| l.id == link) else {
            return;
        };
        let old = self.links.swap_remove(at);
        self.failed(old.server);
        let waiting = self.queries.iter().filter(|(_, q)| q.link == Some(link));
        let mut waiting: Vec<(u64, u16)> = waiting.map(|(id, q)| (q.serial, *id)).collect();
        waiting.sort_unstable();
        for (_, id) in waiting {
            self.retry(id, status);
        }
    }

    /// A message came at the connection `link`. False: it is no right one.
    fn answered(&mut self, link: u32, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return true;
        }
        let Some(m) = message::read(bytes) else {
            return false;
        };
        let Message {
            id,
            is_cut,
            code,
            question,
            records,
        } = m;
        // Not the answer to an open question of this connection: nobody waits for it.
        let Some(q) = self.queries.get_mut(&id) else {
            return true;
        };
        if q.link != Some(link) || !q.question.is(&question) {
            return true;
        }
        if is_cut && !q.use_tcp {
            q.use_tcp = true;
            let (serial, probe) = (q.serial, q.probe);
            self.detach(id);
            self.work.push_back((id, serial, probe));
            return true;
        }
        let (ms, server) = (q.sent.elapsed().as_millis(), self.server_of(link));
        let seconds = self.seconds(Instant::now());
        if let Some(s) = server.and_then(|s| self.servers.get_mut(s)) {
            s.failures = 0;
            s.rested = None;
            if matches!(code, 0 | 3) {
                s.record(seconds, u64::try_from(ms).unwrap_or(u64::MAX >> 8));
            }
        }
        let r = message::status(code, records.len());
        let r = r.map(|()| Answer::Records(question.into_name(), records));
        self.end_query(id, r);
        true
    }

    fn server_of(&self, link: u32) -> Option<usize> {
        self.links.iter().find(|l| l.id == link).map(|l| l.server)
    }

    /// Ends the tries whose time is over.
    fn time_out(&mut self, now: Instant) {
        while let Some(&(due, id)) = self.dues.first()
            && due <= now
        {
            let link = self.queries.get(&id).and_then(|q| q.link);
            if let Some(link) = self.links.iter_mut().find(|l| Some(l.id) == link) {
                // (another port can help if something drops the datagrams of this one)
                link.is_old = true;
                let server = link.server;
                self.failed(server);
            }
            self.retry(id, Status::Timeout);
        }
    }

    /// The timer rings when the first time is over.
    fn set_timer(&mut self) {
        let Some(&(due, _)) = self.dues.first() else {
            self.timer = None;
            return;
        };
        let due = tokio::time::Instant::from_std(due);
        match (&mut self.timer, &self.rt) {
            (Some(timer), _) if timer.deadline() == due => {}
            (Some(timer), _) => timer.as_mut().reset(due),
            (None, Some(rt)) => {
                let _in = rt.enter();
                self.timer = Some(Box::pin(tokio::time::sleep_until(due)));
            }
            (None, None) => {}
        }
        // (a pass sets its waker)
    }

    /// A pass: what came, what the sockets have room for, and the times that are over.
    fn serve(&mut self, scratch: &mut [u8]) {
        let waker = self.src.waker.clone();
        let mut cx = Context::from_waker(&waker);
        loop {
            let links: Vec<u32> = self.links.iter().map(|l| l.id).collect();
            for id in links {
                if let Read::Broken(status) = self.serve_link(id, &mut cx, scratch) {
                    self.broken(id, status);
                }
            }
            self.time_out(Instant::now());
            let has_work = !self.work.is_empty();
            self.run();
            let rings = self
                .timer
                .as_mut()
                .is_some_and(|t| t.as_mut().poll(&mut cx).is_ready());
            // (a new socket has no waker yet)
            if !has_work && !rings {
                return;
            }
        }
    }

    fn serve_link(&mut self, id: u32, cx: &mut Context<'_>, scratch: &mut [u8]) -> Read {
        for _ in 0..READS {
            let Some(link) = self.links.iter_mut().find(|l| l.id == id) else {
                return Read::Nothing;
            };
            let bytes = match &mut link.wire {
                Wire::Udp { inbox, out } => {
                    while let Some(packet) = out.front() {
                        let sock = &*inbox.sock;
                        if sock.poll_send_ready(cx).is_pending() {
                            break;
                        }
                        let parts = [IoSlice::new(packet)];
                        let sent =
                            sock.try_io(Interest::WRITABLE, || os::send(as_os(sock), &parts, None));
                        match has_room(sent) {
                            Ok(true) => drop(out.pop_front()),
                            Ok(false) => break,
                            Err(_) => return Read::Broken(Status::ConnRefused),
                        }
                    }
                    if !inbox.poll_ready(cx, true) {
                        return Read::Nothing;
                    }
                    match inbox.receive(scratch) {
                        Ok((n, _)) => scratch.get(..n).unwrap_or_default(),
                        // (the readiness is cleared now: the next round sets the waker)
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                        Err(_) => return Read::Broken(Status::ConnRefused),
                    }
                }
                Wire::Tcp { .. } => return self.serve_tcp(id, cx, scratch),
            };
            if !self.answered(id, bytes) {
                return Read::Broken(Status::BadResp);
            }
        }
        self.src.requeue();
        Read::Nothing
    }

    /// The pass of a TCP connection: each message has its length in 2 bytes before it.
    fn serve_tcp(&mut self, id: u32, cx: &mut Context<'_>, scratch: &mut [u8]) -> Read {
        let mut is_over = false;
        for _ in 0..READS {
            let Some(link) = self.links.iter_mut().find(|l| l.id == id) else {
                return Read::Nothing;
            };
            let Wire::Tcp {
                connecting,
                stream,
                out,
                sent,
                input,
            } = &mut link.wire
            else {
                return Read::Nothing;
            };
            if let Some(c) = connecting {
                match c.as_mut().poll(cx) {
                    Poll::Pending => return Read::Nothing,
                    Poll::Ready(Err(_)) => return Read::Broken(Status::ConnRefused),
                    Poll::Ready(Ok(s)) => *stream = Some(s),
                }
                *connecting = None;
            }
            let Some(s) = stream else {
                return Read::Nothing;
            };
            while let Some(rest) = out.get(*sent..).filter(|r| !r.is_empty()) {
                match Pin::new(&mut *s).poll_write(cx, rest) {
                    Poll::Pending => break,
                    Poll::Ready(Ok(n)) if n > 0 => *sent += n,
                    Poll::Ready(_) => return Read::Broken(Status::ConnRefused),
                }
            }
            if *sent >= out.len() {
                out.clear();
                *sent = 0;
            }
            let mut buf = ReadBuf::new(scratch);
            match Pin::new(&mut *s).poll_read(cx, &mut buf) {
                Poll::Pending => return Read::Nothing,
                Poll::Ready(Ok(())) if !buf.filled().is_empty() => {
                    input.extend_from_slice(buf.filled());
                }
                Poll::Ready(_) => is_over = true,
            }
            let mut all = std::mem::take(input);
            let mut rest = all.as_slice();
            while let Some((len, more)) = rest.split_first_chunk::<2>()
                && let Some((one, more)) =
                    more.split_at_checked(usize::from(u16::from_be_bytes(*len)))
            {
                rest = more;
                if !self.answered(id, one) {
                    return Read::Broken(Status::BadResp);
                }
            }
            let used = all.len() - rest.len();
            all.drain(..used);
            let link = self.links.iter_mut().find(|l| l.id == id);
            if let Some(Wire::Tcp { input, .. }) = link.map(|l| &mut l.wire) {
                *input = all;
            }
            if is_over {
                // (the server closes after its last answer: that is no failure)
                let is_idle = self.links.iter().any(|l| l.id == id && l.open == 0);
                return match is_idle {
                    true => Read::Nothing,
                    false => Read::Broken(Status::ConnRefused),
                };
            }
        }
        self.src.requeue();
        Read::Nothing
    }
}

impl Link {
    /// Sends the question `packet`, or keeps it until there is room.
    fn write(&mut self, packet: &[u8]) -> io::Result<()> {
        match &mut self.wire {
            Wire::Udp { inbox, out } => {
                // (not by tokio: it knows nothing of a new socket before the first pass)
                if !out.is_empty()
                    || !has_room(os::send(as_os(&*inbox.sock), &[IoSlice::new(packet)], None))?
                {
                    out.push_back(packet.to_vec());
                }
            }
            Wire::Tcp { out, .. } => {
                let len = u16::try_from(packet.len()).unwrap_or(u16::MAX);
                out.extend(len.to_be_bytes());
                out.extend(packet);
            }
        }
        Ok(())
    }
}

/// The system took the datagram of a call with the result `sent`. False: it has no room for it now.
fn has_room(sent: io::Result<()>) -> io::Result<bool> {
    match sent {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
        // (the queue of the card is full, and no event tells when it is not: the datagram is lost)
        Err(e) if os::no_room(&e) => Ok(true),
        Err(e) => Err(e),
    }
}

/// The name whose PTR records have the names of `ip`.
fn name_of(ip: IpAddr) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    // (a write to a String has no error)
    match ip {
        IpAddr::V4(ip) => {
            for b in ip.octets().iter().rev() {
                let _ = write!(out, "{b}.");
            }
            out.push_str("in-addr.arpa");
        }
        IpAddr::V6(ip) => {
            for b in ip.octets().iter().rev() {
                let _ = write!(out, "{:x}.{:x}.", b & 15, b >> 4);
            }
            out.push_str("ip6.arpa");
        }
    }
    out
}

/// The names in the PTR records of an answer.
pub(crate) fn names_in(records: Vec<Record>) -> Vec<String> {
    let records = records.into_iter().filter(Record::is_in);
    let names = records.filter_map(|r| match r.data {
        Rdata::Ptr(name) => Some(name),
        _ => None,
    });
    names.collect()
}

impl Net {
    fn dns(&mut self, id: u32) -> Option<&mut Channel> {
        match self.slots.get_mut(index(id)) {
            Some(Slot::Dns(c)) => Some(c),
            _ => None,
        }
    }

    /// A new channel with the servers of the system: its id.
    pub(crate) fn dns_new(&mut self, options: Waits) -> u32 {
        let list = Arc::clone(self.ready.get_or_insert_with(Arc::default));
        let id = self.alloc();
        if let Some(slot) = self.slots.get_mut(index(id)) {
            *slot = Slot::Dns(Box::new(Channel::new(Source::new(id, &list), options)));
        }
        id
    }

    /// Nobody has the channel `id` any more.
    pub(crate) fn dns_free(&mut self, id: u32) {
        if self.dns(id).is_some() {
            if let Some(slot) = self.slots.get_mut(index(id)) {
                *slot = Slot::Free;
            }
            self.free.push(id);
        }
    }

    /// Asks `ask` at the channel `id`. The end is a [`Task::Completion`] for `op`, always in a later POLL.
    pub(crate) fn dns_ask(&mut self, id: u32, op: u32, ask: Ask<'_>, rt: &Rt) {
        if self.scratch.is_empty() {
            self.scratch = Room::zeroed(SCRATCH);
        }
        match self.dns(id) {
            Some(c) => {
                c.rt.get_or_insert_with(|| rt.clone());
                c.ask(op, ask);
                c.src.requeue();
            }
            None => {
                self.answers.insert(op, Err(Status::Destruction));
            }
        }
    }

    /// The end of the question `op`.
    pub(crate) fn dns_take(&mut self, op: u32) -> Option<Outcome> {
        self.answers.remove(&op)
    }

    /// Ends the open questions of the channel `id`.
    pub(crate) fn dns_cancel(&mut self, id: u32) {
        if let Some(c) = self.dns(id) {
            c.end_all(Status::Cancelled);
            c.run();
            c.src.requeue();
        }
    }

    /// The servers of the channel `id`, the best one first.
    pub(crate) fn dns_servers(&mut self, id: u32) -> Vec<SocketAddr> {
        let Some(c) = self.dns(id) else {
            return Vec::new();
        };
        let mut all: Vec<&Server> = c.servers.iter().collect();
        all.sort_by_key(|s| s.key());
        all.into_iter().map(|s| s.addr).collect()
    }

    /// Sets the servers of the channel `id`. False: it has open questions.
    pub(crate) fn dns_set_servers(&mut self, id: u32, servers: &[SocketAddr]) -> bool {
        let Some(c) = self.dns(id) else {
            return true;
        };
        if c.queries.values().any(|q| q.op.is_some()) {
            return false;
        }
        // (only tests of servers can be open)
        c.end_all(Status::Cancelled);
        let mut old = std::mem::take(&mut c.servers);
        for addr in servers {
            let is_it = |s: &Server| s.addr.ip() == addr.ip() && s.addr.port() == addr.port();
            if c.servers.iter().any(is_it) {
                continue;
            }
            let known = old.iter().position(is_it).map(|at| old.swap_remove(at));
            c.servers.push(known.unwrap_or_else(|| Server::new(*addr)));
        }
        c.is_default &= servers.is_empty();
        true
    }

    /// The addresses of this machine that the questions of the channel `id` come from.
    pub(crate) fn dns_set_local(&mut self, id: u32, v4: Option<Ipv4Addr>, v6: Option<Ipv6Addr>) {
        if let Some(c) = self.dns(id) {
            // (the address for none is no address, as in c-ares)
            c.local = (
                v4.filter(|ip| !ip.is_unspecified()),
                v6.filter(|ip| !ip.is_unspecified()),
            );
        }
    }

    /// The pass came to the channel `id`.
    pub(super) fn serve_dns(&mut self, id: u32, out: &mut Vec<Task>) -> bool {
        let Some(Slot::Dns(c)) = self.slots.get_mut(index(id)) else {
            return false;
        };
        c.serve(self.scratch.get_mut());
        let done = std::mem::take(&mut c.done);
        let has_some = !done.is_empty();
        for (op, r) in done {
            self.answers.insert(op, r);
            out.push(Task::Completion { op, result: Ok(0) });
        }
        has_some
    }
}

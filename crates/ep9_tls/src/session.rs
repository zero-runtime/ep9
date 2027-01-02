//! Sessions: those of clients by a token, and the tickets of a server.
//!
//! rustls gives the session of a client as a Rust value that has no bytes. So `getSession()` and the event 'session'
//! give 32 random bytes that name an entry of a table of this process. The table holds [`MOST`] sessions; the oldest
//! goes first. A token of another process names nothing: the connection makes a full handshake.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::hmac;
use aws_lc_rs::rand;
use rustls::NamedGroup;
use rustls::client::{ClientSessionStore, Tls12ClientSessionValue, Tls13ClientSessionValue};
use rustls::pki_types::ServerName;
use rustls::server::{ProducesTickets, StoresServerSessions};

use crate::current::{self, Session};

/// The name of a session of a client.
pub type Token = [u8; 32];

/// The most sessions that the table holds. An entry is a few KB: the chain of the server.
const MOST: usize = 2048;

#[derive(Default)]
struct Table {
    of: HashMap<Token, Session>,
    order: VecDeque<Token>,
}

static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(Mutex::default);

/// A random 32-byte token, or `None` if the CSPRNG failed.
pub(crate) fn token() -> Option<Token> {
    let mut t = [0u8; 32];
    rand::fill(&mut t).ok()?;
    Some(t)
}

/// Puts a session into the table, returning its random token (or `None` if RNG failed).
pub(crate) fn keep(s: Session) -> Option<Token> {
    let t = token()?;
    let mut table = TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    if table.order.len() >= MOST
        && let Some(oldest) = table.order.pop_front()
    {
        table.of.remove(&oldest);
    }
    table.order.push_back(t);
    table.of.insert(t, s);
    Some(t)
}

/// The session with this name.
pub(crate) fn find(t: &[u8]) -> Option<Session> {
    let t = Token::try_from(t).ok()?;
    let table = TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    table.of.get(&t).cloned()
}

/// What rustls asks a client for. The name of the server is not looked at: the program chose the session.
#[derive(Debug)]
pub(crate) struct ClientSessions;

impl ClientSessionStore for ClientSessions {
    fn set_kx_hint(&self, _server_name: ServerName<'static>, _group: NamedGroup) {}

    fn kx_hint(&self, _server_name: &ServerName<'_>) -> Option<NamedGroup> {
        None
    }

    fn set_tls12_session(&self, _server_name: ServerName<'static>, value: Tls12ClientSessionValue) {
        current::with(|n| n.got.push(Session::V12(value)));
    }

    fn tls12_session(&self, _server_name: &ServerName<'_>) -> Option<Tls12ClientSessionValue> {
        current::with(|n| match &n.offered {
            Some(Session::V12(v)) => Some(v.clone()),
            _ => None,
        })
    }

    fn remove_tls12_session(&self, _server_name: &ServerName<'static>) {
        current::with(|n| {
            if matches!(n.offered, Some(Session::V12(_))) {
                n.offered = None;
            }
        });
    }

    fn insert_tls13_ticket(
        &self,
        _server_name: ServerName<'static>,
        value: Tls13ClientSessionValue,
    ) {
        current::with(|n| n.fresh_v13.push(value));
    }

    fn take_tls13_ticket(
        &self,
        _server_name: &ServerName<'static>,
    ) -> Option<Tls13ClientSessionValue> {
        current::with(|n| match &n.offered {
            Some(Session::V13(v)) => v.lock().unwrap_or_else(PoisonError::into_inner).pop(),
            _ => None,
        })
    }
}

/// The sessions that the program of a server keeps: `newSession` and `resumeSession`. What the program gets is
/// `1 | time (8) | length of the context (1) | sessionIdContext | the session`: the same store may serve two servers, and a
/// session of one of them, or one that is too old, is none for the other (OpenSSL: `ssl_get_prev_session`).
#[derive(Debug)]
pub(crate) struct ServerSessions;

impl Tickets {
    /// The head of a session that the program keeps.
    fn head(&self, made: u64) -> Option<Vec<u8>> {
        let len = u8::try_from(self.context.len()).ok()?;
        Some([&[1], &made.to_be_bytes()[..], &[len], &self.context].concat())
    }

    /// The session in `kept`, if it is one of ours and not too old.
    fn kept(&self, kept: &[u8]) -> Option<Vec<u8>> {
        let made = u64::from_be_bytes(*kept.get(1..)?.first_chunk::<8>()?);
        let session = kept.strip_prefix(self.head(made)?.as_slice())?;
        self.is_fresh(made).then(|| session.to_vec())
    }

    /// Was it made in the last [`Tickets::lifetime`] seconds?
    fn is_fresh(&self, made: u64) -> bool {
        now().saturating_sub(made) <= u64::from(self.lifetime)
    }
}

impl StoresServerSessions for ServerSessions {
    fn put(&self, key: Vec<u8>, value: Vec<u8>) -> bool {
        current::with(|n| {
            let head = n.bound.as_ref().and_then(|t| t.head(now()));
            match (&mut n.stored, head) {
                (Some(list), Some(head)) => {
                    list.push((key, [head, value].concat()));
                    true
                }
                _ => false,
            }
        })
    }

    fn get(&self, _key: &[u8]) -> Option<Vec<u8>> {
        current::with(|n| n.bound.as_ref()?.kept(n.loaded.as_ref()?))
    }

    fn take(&self, key: &[u8]) -> Option<Vec<u8>> {
        let found = self.get(key);
        current::with(|n| n.loaded = None);
        found
    }

    fn can_cache(&self) -> bool {
        current::with(|n| n.stored.is_some())
    }
}

/// The tickets of a context: `ticketKeys`, 48 bytes. A ticket is
/// `name (16) | time (8) | salt (16) | AES-256-GCM of the session | tag (16)`, and a ticket of another
/// `sessionIdContext` does not open.
///
/// Each ticket has a key of its own, out of the secret and what stands before the sealed part. Servers may share the
/// keys for months, and a nonce of 12 random bytes under one key is good for 2^32 tickets only: two with the same
/// nonce would give away the key of the tag, and with it forged sessions.
pub(crate) struct Tickets {
    name: [u8; 16],
    secret: hmac::Key,
    context: Vec<u8>,
    /// Seconds.
    lifetime: u32,
    is_on: bool,
}

impl std::fmt::Debug for Tickets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tickets")
    }
}

/// The part of a ticket before the sealed one, and where the time in it ends.
const HEAD: usize = 40;
const TIME: usize = 24;

impl Tickets {
    pub(crate) fn new(
        keys: &[u8],
        context: &[u8],
        lifetime: u32,
        is_on: bool,
    ) -> Option<Arc<Tickets>> {
        let (name, secret) = keys.split_first_chunk::<16>()?;
        Some(Arc::new(Tickets {
            name: *name,
            secret: hmac::Key::new(hmac::HMAC_SHA256, secret),
            context: context.to_vec(),
            lifetime,
            is_on,
        }))
    }

    /// What is bound to a ticket: its head and the context.
    fn bound(&self, head: &[u8]) -> Aad<Vec<u8>> {
        Aad::from([head, &self.context].concat())
    }

    /// The key of the ticket with this head. It seals one message, so its nonce is always the same.
    fn key(&self, head: &[u8; HEAD]) -> Option<(LessSafeKey, Nonce)> {
        let mut made = hmac::Context::with_key(&self.secret);
        made.update(b"ep9 session ticket");
        made.update(head);
        let key = UnboundKey::new(&AES_256_GCM, made.sign().as_ref()).ok()?;
        let nonce = Nonce::assume_unique_for_key([0; NONCE_LEN]);
        Some((LessSafeKey::new(key), nonce))
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

impl ProducesTickets for Tickets {
    fn enabled(&self) -> bool {
        self.is_on
    }

    fn lifetime(&self) -> u32 {
        self.lifetime
    }

    fn encrypt(&self, plain: &[u8]) -> Option<Vec<u8>> {
        let mut head = [0u8; HEAD];
        head[..16].copy_from_slice(&self.name);
        head[16..TIME].copy_from_slice(&now().to_be_bytes());
        rand::fill(&mut head[TIME..]).ok()?;
        let (key, nonce) = self.key(&head)?;
        let mut out = Vec::with_capacity(HEAD + plain.len() + AES_256_GCM.tag_len());
        out.extend_from_slice(&head);
        out.extend_from_slice(plain);
        let tag = key
            .seal_in_place_separate_tag(nonce, self.bound(&head), &mut out[HEAD..])
            .ok()?;
        out.extend_from_slice(tag.as_ref());
        Some(out)
    }

    fn decrypt(&self, ticket: &[u8]) -> Option<Vec<u8>> {
        let (head, body) = ticket.split_first_chunk::<HEAD>()?;
        let (name, made) = head.split_first_chunk::<16>()?;
        let made = u64::from_be_bytes(*made.first_chunk::<8>()?);
        if *name != self.name || !self.is_fresh(made) {
            return None;
        }
        let (key, nonce) = self.key(head)?;
        let mut body = body.to_vec();
        let plain = key.open_in_place(nonce, self.bound(head), &mut body).ok()?;
        let len = plain.len();
        body.truncate(len);
        Some(body)
    }
}

/// The `sessionIdContext` of a server whose program runs with these arguments: 32 characters, as node makes it.
pub fn context_id(argv: &[u8]) -> String {
    use aws_lc_rs::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
    let sum = digest(&SHA1_FOR_LEGACY_USE_ONLY, argv);
    let bytes = sum.as_ref().iter().take(16);
    bytes.map(|b| format!("{b:02x}")).collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key of a ticket is `HMAC-SHA256(secret, label | name | time | salt)` and seals this ticket only. (With one key for
    /// all of them, two with the same nonce would give away the key of the tag.)
    #[test]
    fn a_ticket_has_a_key_of_its_own() {
        let keys = std::array::from_fn::<u8, 48, _>(|i| i as u8);
        let t = Tickets::new(&keys, b"context", 300, true).unwrap();
        let (a, b) = (
            t.encrypt(b"session").unwrap(),
            t.encrypt(b"session").unwrap(),
        );
        assert_ne!(a[TIME..HEAD], b[TIME..HEAD]);
        for ticket in [&a, &b] {
            assert_eq!(t.decrypt(ticket).unwrap(), b"session");
            let (head, body) = ticket.split_at(HEAD);
            let secret = hmac::Key::new(hmac::HMAC_SHA256, &keys[16..]);
            let key = hmac::sign(&secret, &[b"ep9 session ticket", head].concat());
            let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_ref()).unwrap());
            let nonce = Nonce::assume_unique_for_key([0; NONCE_LEN]);
            let bound = Aad::from([head, b"context"].concat());
            let mut body = body.to_vec();
            assert_eq!(
                key.open_in_place(nonce, bound, &mut body).unwrap(),
                b"session"
            );
        }
        // the head of one with the sealed part of the other, and each byte changed
        assert!(t.decrypt(&[&a[..HEAD], &b[HEAD..]].concat()).is_none());
        for i in 0..a.len() {
            let mut bad = a.clone();
            bad[i] ^= 1;
            assert!(t.decrypt(&bad).is_none(), "{i}");
            assert!(t.decrypt(&a[..i]).is_none(), "{i}");
        }
        let other = Tickets::new(&keys, b"other", 300, true).unwrap();
        assert!(other.decrypt(&a).is_none());
    }
}

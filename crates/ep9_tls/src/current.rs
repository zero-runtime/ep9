//! What rustls tells and asks in its callbacks, for the connection that runs now.
//!
//! The traits of rustls (`KeyLog`, `ClientSessionStore`, `StoresServerSessions`, `ServerCertVerifier`) get no handle of
//! the connection, and a client resumes a session only with the same verifier and the same source of certificates as
//! before (rustls compares the pointers). So these are one value for the program, and what differs between
//! connections is here: [`run`] puts the [`Notes`] of a connection into a place of the thread, calls rustls, and takes
//! them out again.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use crate::export::Secret;
use crate::session::Tickets;
use rustls::SignatureScheme;
use rustls::client::{Tls12ClientSessionValue, Tls13ClientSessionValue};
use rustls::sign::CertifiedKey;

/// A session of a client. A ticket of TLS 1.3 is good for one connection (RFC 8446 appendix C.4), and rustls gives no
/// copy of one. So each token of a connection names all tickets of that connection that are left.
#[derive(Clone, Debug)]
pub(crate) enum Session {
    V12(Tls12ClientSessionValue),
    V13(Arc<Mutex<Few<Tls13ClientSessionValue>>>),
}

/// The last [`Few::MOST`] values. A server may send tickets for as long as the connection lives, and only the last ones are
/// of use (rustls keeps the same number of them for a server).
#[derive(Debug)]
pub(crate) struct Few<T>(VecDeque<T>);

impl<T> Default for Few<T> {
    fn default() -> Few<T> {
        Few(VecDeque::new())
    }
}

impl<T> Few<T> {
    const MOST: usize = 8;

    pub(crate) fn push(&mut self, new: T) {
        if self.0.len() >= Few::<T>::MOST {
            self.0.pop_front();
        }
        self.0.push_back(new);
    }

    /// Takes the last one.
    pub(crate) fn pop(&mut self) -> Option<T> {
        self.0.pop_back()
    }
}

/// The notes of one connection.
#[derive(Default)]
pub(crate) struct Notes {
    /// Lines of the key log; `None`: nobody listens.
    pub keylog: Option<Vec<Vec<u8>>>,
    /// The signature schemes of `sigalgs`.
    pub schemes: Option<Arc<[SignatureScheme]>>,
    /// The certificates that a client can show.
    pub identities: Vec<Arc<CertifiedKey>>,
    /// The session that a client offers.
    pub offered: Option<Session>,
    /// The sessions that a client got (TLS 1.2), and newly received TLS 1.3 tickets waiting to be pooled.
    pub got: Vec<Session>,
    pub fresh_v13: Vec<Tls13ClientSessionValue>,
    pub tickets: Arc<Mutex<Few<Tls13ClientSessionValue>>>,
    /// The secret for `exportKeyingMaterial`.
    pub secret: Option<Secret>,
    /// The OCSP answer of a server.
    pub ocsp: Option<Vec<u8>>,
    /// A session that a server makes: its id and its bytes. `None`: the server keeps none.
    pub stored: Option<Vec<(Vec<u8>, Vec<u8>)>>,
    /// Does the client of a server connection offer TLS 1.2 at most?
    pub is_old: bool,
    /// The session that the program found for the id of a client.
    pub loaded: Option<Vec<u8>>,
    /// The tickets of a server connection: a session that the program keeps has the same bounds as a ticket.
    pub bound: Option<Arc<Tickets>>,
}

thread_local! {
    static NOW: RefCell<Notes> = RefCell::default();
}

/// Runs `f`, a call of rustls, with these notes.
pub(crate) fn run<R>(notes: &mut Notes, f: impl FnOnce() -> R) -> R {
    swap(notes);
    let r = f();
    swap(notes);
    r
}

fn swap(notes: &mut Notes) {
    NOW.with_borrow_mut(|now| std::mem::swap(now, notes));
}

/// Looks at the notes of the connection that runs now. A callback of rustls holds no other borrow of them.
pub(crate) fn with<R>(f: impl FnOnce(&mut Notes) -> R) -> R {
    NOW.with_borrow_mut(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_keeps_few_tickets() {
        let mut few = Few::default();
        (0..10_000).for_each(|i| few.push(i));
        let left = std::iter::from_fn(|| few.pop()).collect::<Vec<i32>>();
        assert_eq!(left, (9992..10_000).rev().collect::<Vec<i32>>());
    }
}

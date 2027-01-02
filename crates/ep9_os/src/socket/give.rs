//! A socket that goes to another process over a channel between the two: what `child_process.fork` and `cluster`
//! need.
//!
//! ```text
//!  Linux, macOS   pair() ─► two local sockets, one for the child
//!                 send(channel, bytes, socket)   the descriptor goes with the first byte (SCM_RIGHTS)
//!                 receive(channel, to, got)      the bytes, and the descriptors that came with them
//!  Windows        describe(socket, pid) ─► a text of 628 bytes that only the process `pid` can use ─► open(text)
//!                 (WSADuplicateSocketW: the channel is a named pipe, and the text is a part of its bytes)
//! ```
//!
//! `copy_of` (unix) is a second descriptor for one that the program knows by its number only.
//! [`kind_of`] says what a socket is that came from somewhere else.

#[cfg(unix)]
#[allow(unsafe_code)]
#[path = "give/unix.rs"]
mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "give/windows.rs"]
mod sys;

#[cfg(windows)]
pub use sys::{Acceptor, DESCRIPTION, describe, kind_of, open};
#[cfg(unix)]
pub use sys::{copy_of, kind_of, pair, receive, send};

/// What a descriptor of somebody else is (libuv: `uv_guess_handle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Tcp,
    /// A local socket.
    Local,
    Udp,
    Other,
}

#[cfg(all(test, unix, not(miri)))]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::os::fd::{AsFd as _, OwnedFd};
    use std::os::unix::net::UnixStream;

    use super::*;

    /// A listener goes over the channel with the bytes of its message, and works on the other side.
    #[test]
    fn a_listener_goes_over_the_channel() {
        let (near, far) = pair().unwrap();
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = door.local_addr().unwrap();
        assert_eq!(send(near.as_fd(), b"first", None).unwrap(), 5);
        assert_eq!(
            send(near.as_fd(), b"take it", Some(door.as_fd())).unwrap(),
            7
        );
        drop(door);
        let (mut bytes, mut got) = ([0; 64], Vec::<OwnedFd>::new());
        let mut all = Vec::new();
        while all.len() < 12 {
            let n = receive(far.as_fd(), &mut bytes, &mut got).unwrap();
            all.extend_from_slice(&bytes[..n]);
        }
        assert_eq!(all, b"firsttake it");
        assert_eq!(got.len(), 1);
        let fd = got.pop().unwrap();
        assert_eq!(kind_of(fd.as_fd()), Kind::Tcp);
        let door = TcpListener::from(fd);
        door.set_nonblocking(false).unwrap();
        let mut client = TcpStream::connect(addr).unwrap();
        let (mut server, _) = door.accept().unwrap();
        client.write_all(b"hello").unwrap();
        drop(client);
        let mut text = String::new();
        server.read_to_string(&mut text).unwrap();
        assert_eq!(text, "hello");
    }

    /// The near end never blocks, and its end is the end of the far one.
    #[test]
    fn the_ends_of_a_pair() {
        let (near, far) = pair().unwrap();
        let (mut bytes, mut got) = ([0; 8], Vec::<OwnedFd>::new());
        let e = receive(near.as_fd(), &mut bytes, &mut got).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock);
        drop(near);
        assert_eq!(receive(far.as_fd(), &mut bytes, &mut got).unwrap(), 0);
        let (a, b) = UnixStream::pair().unwrap();
        drop(b);
        assert!(send(a.as_fd(), b"x", None).is_err());
    }

    #[test]
    fn the_kinds_of_a_descriptor() {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_eq!(kind_of(udp.as_fd()), Kind::Udp);
        let (a, _b) = pair().unwrap();
        assert_eq!(kind_of(a.as_fd()), Kind::Local);
        let (from, _to) = std::io::pipe().unwrap();
        assert_eq!(kind_of(from.as_fd()), Kind::Other);
    }
}

#[cfg(all(test, windows, not(miri)))]
#[allow(clippy::unwrap_used)]
mod windows_tests {
    use std::io::{Read as _, Write as _};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    use std::os::windows::io::{AsSocket as _, OwnedSocket};
    use std::sync::Arc;

    use super::*;

    /// Two duplicated handles accepting via `Acceptor` on one incoming connection: one accepts, and
    /// the other cancels cleanly via its bell without blocking.
    #[test]
    fn duplicated_listener_accepts_and_cancels_cleanly() {
        let base = super::super::tcp(false).unwrap();
        let lo = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        super::super::bind(base.as_socket(), &lo, super::super::BindFlags::default()).unwrap();
        super::super::listen(base.as_socket(), 16).unwrap();
        let pid = std::process::id();
        let dup_a = open(&describe(base.as_socket(), pid).unwrap()).unwrap();
        let dup_b = open(&describe(base.as_socket(), pid).unwrap()).unwrap();
        let base_listener = TcpListener::from(base);
        let addr = base_listener.local_addr().unwrap();

        let bell_a = Arc::new(crate::pipe::Bell::new().unwrap());
        let bell_b = Arc::new(crate::pipe::Bell::new().unwrap());
        let mut acc_a = Acceptor::new(Arc::new(dup_a)).unwrap();
        let mut acc_b = Acceptor::new(Arc::new(dup_b)).unwrap();

        let (tx, rx) = std::sync::mpsc::channel::<(usize, Option<OwnedSocket>)>();
        let (tx_a, tx_b) = (tx.clone(), tx);
        let (ba, bb) = (Arc::clone(&bell_a), Arc::clone(&bell_b));
        let ta = std::thread::spawn(move || {
            let _ = tx_a.send((0, acc_a.accept(&ba).unwrap()));
        });
        let tb = std::thread::spawn(move || {
            let _ = tx_b.send((1, acc_b.accept(&bb).unwrap()));
        });

        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(b"ok").unwrap();
        let (winner, accepted) = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let mut server = TcpStream::from(accepted.unwrap());
        server.set_nonblocking(false).unwrap();
        let mut buf = [0u8; 2];
        server.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ok");
        assert!(server.peer_addr().is_ok());
        assert!(server.local_addr().is_ok());

        // Cancel the losing acceptor and verify it exits promptly rather than hanging in accept().
        if winner == 0 {
            bell_b.ring();
        } else {
            bell_a.ring();
        }
        let (_, second) = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(second.is_none());
        ta.join().unwrap();
        tb.join().unwrap();
        drop(base_listener);
    }
}

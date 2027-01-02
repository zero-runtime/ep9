//! The bytes on a channel between two processes on Windows (libuv's `uv__ipc_frame_header_t`, MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js"). ep9 has the same, so that a child of node can be ep9 and the other way round.
//!
//! ```text
//!  16 bytes   flags  0  count of the data  0        each 4 bytes, the small end first
//!  632 bytes  the text of a socket (ep9_os `socket::give`), the error of a listener  only with flag 2
//!  the data                                                                          only with flag 1
//! ```

const HAS_DATA: u32 = 1;
const HAS_SOCKET: u32 = 2;
const IS_CONNECTION: u32 = 4;
const HEAD: usize = 16;
/// The size of the text of a socket, and of the number behind it.
const TEXT: usize = 628;
const SOCKET: usize = TEXT + 4;

/// One write: the data, and the text of a socket (with the number behind it) with "it is a connection".
pub(super) fn of(data: &[u8], socket: Option<(&[u8], bool)>) -> Vec<u8> {
    let mut flags = if data.is_empty() { 0 } else { HAS_DATA };
    if let Some((_, is_connection)) = socket {
        flags |= HAS_SOCKET | if is_connection { IS_CONNECTION } else { 0 };
    }
    let count = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(HEAD + SOCKET + data.len());
    for n in [flags, 0, count, 0] {
        out.extend(n.to_le_bytes());
    }
    if let Some((text, _)) = socket {
        out.extend(text);
        out.resize(HEAD + SOCKET, 0);
    }
    out.extend(data);
    out
}

/// The reader of the frames.
#[derive(Default)]
pub(super) struct Frames {
    /// A head or a text of which a part has come.
    part: Vec<u8>,
    /// So much of the data of the frame is still to come.
    left: usize,
}

/// The bytes are no frames.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Bad;

impl Frames {
    /// Takes the next bytes: the data goes to `to`, the text of each socket to `socket`, with the number behind it and
    /// with "it is a connection".
    pub(super) fn take(
        &mut self,
        mut bytes: &[u8],
        to: &mut Vec<u8>,
        mut socket: impl FnMut(&[u8], i32, bool),
    ) -> Result<(), Bad> {
        while !bytes.is_empty() {
            if self.left > 0 {
                let (data, rest) = bytes.split_at(self.left.min(bytes.len()));
                to.extend(data);
                self.left -= data.len();
                bytes = rest;
                continue;
            }
            let need = self.need()?;
            let (more, rest) = bytes.split_at((need - self.part.len()).min(bytes.len()));
            self.part.extend(more);
            bytes = rest;
            if self.part.len() < self.need()? {
                continue;
            }
            let (flags, count) = self.head().unwrap_or_default();
            if flags & HAS_SOCKET != 0
                && let Some(all) = self.part.get(HEAD..HEAD + SOCKET)
                && let Some((text, number)) = all.split_last_chunk::<4>()
            {
                let is_connection = flags & IS_CONNECTION != 0;
                socket(text, i32::from_le_bytes(*number), is_connection);
            }
            self.left = count;
            self.part.clear();
        }
        Ok(())
    }

    fn head(&self) -> Option<(u32, usize)> {
        let (numbers, _) = self.part.get(..HEAD)?.as_chunks::<4>();
        let [flags, _, count, _] = numbers else {
            return None;
        };
        Some((
            u32::from_le_bytes(*flags),
            u32::from_le_bytes(*count) as usize,
        ))
    }

    /// The size of the head, with the text if the head is there and says that one comes.
    fn need(&self) -> Result<usize, Bad> {
        match self.head() {
            None => Ok(HEAD),
            Some((flags, _)) if flags & !(HAS_DATA | HAS_SOCKET | IS_CONNECTION) != 0 => Err(Bad),
            Some((flags, _)) if flags & HAS_SOCKET != 0 => Ok(HEAD + SOCKET),
            Some(_) => Ok(HEAD),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frames come out as they went in, for every way to cut their bytes.
    #[test]
    fn frames_come_back_in_every_cut() {
        let text: Vec<u8> = (0..TEXT).map(|i| i as u8).collect();
        let late = [text.as_slice(), &10048i32.to_le_bytes()].concat();
        let mut wire = of(b"{\"a\":1}\n", None);
        wire.extend(of(b"with a socket", Some((&text, true))));
        wire.extend(of(b"", Some((&late, false))));
        wire.extend(of(b"end", None));
        for size in [1, 2, 3, 15, 16, 17, 100, 631, 1000, wire.len()] {
            let (mut f, mut data, mut sockets) = (Frames::default(), Vec::new(), Vec::new());
            for part in wire.chunks(size) {
                let r = f.take(part, &mut data, |t, number, is_connection| {
                    assert_eq!(t, text);
                    sockets.push((number, is_connection));
                });
                assert_eq!(r, Ok(()));
            }
            assert_eq!(data, b"{\"a\":1}\nwith a socketend", "{size}");
            assert_eq!(sockets, [(0, true), (10048, false)]);
        }
    }

    #[test]
    fn other_bytes_are_refused() {
        let mut data = Vec::new();
        let r = Frames::default().take(&[0xFF; 40], &mut data, |_, _, _| {});
        assert_eq!(r, Err(Bad));
    }
}

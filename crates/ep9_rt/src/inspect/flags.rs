//! The flags of the debugger, as node has them:
//!
//! | Flag | What |
//! |---|---|
//! | `--inspect[=[host:]port]` | listen for a client; the program runs |
//! | `--inspect-brk[=[host:]port]` | the program waits for a client and pauses at its first statement |
//! | `--inspect-port=[host:]port` | only the port |
//!
//! The address is 127.0.0.1:9229; port 0 is any free port. The host can only be `127.0.0.1` or
//! `localhost`, which means the same: node listens on any address, this version does not.

/// The one address that the debugger listens on. Only programs of this machine reach it.
pub(super) const HOST: &str = "127.0.0.1";
const PORT: u16 = 9229;

/// Where the debugger listens, and whether the program waits for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectOptions {
    /// The program waits for a client and pauses at its first statement.
    pub brk: bool,
    /// A port of 127.0.0.1; 0: any free one.
    pub port: u16,
}

/// The flags of a command line, as they come.
#[derive(Debug, Default)]
pub(crate) struct Flags {
    on: bool,
    brk: bool,
    port: Option<u16>,
}

impl Flags {
    /// Takes `arg` if it is a flag of the debugger.
    pub(crate) fn take(&mut self, arg: &str) -> Option<Result<(), String>> {
        let (name, address) = match arg.split_once('=') {
            Some((name, address)) => (name, Some(address)),
            None => (arg, None),
        };
        match name {
            "--inspect" => self.on = true,
            "--inspect-brk" => (self.on, self.brk) = (true, true),
            "--inspect-port" if address.is_some() => {}
            "--inspect-port" => return Some(Err("--inspect-port needs a value".into())),
            _ => return None,
        }
        Some(address.map_or(Ok(()), |a| self.address(name, a)))
    }

    fn address(&mut self, name: &str, address: &str) -> Result<(), String> {
        let bad = || format!("bad {name} value {address:?} ([127.0.0.1:]port)");
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let (host, port) = if digits(address) {
            (HOST, Some(address))
        } else if address.starts_with('[') || address.matches(':').count() > 1 {
            // An IPv6 address.
            (address, None)
        } else {
            match address.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (address, None),
            }
        };
        if host.is_empty() {
            return Err(bad());
        }
        // A client can read files and run code as this program, and no password protects that.
        if host != HOST && host != "localhost" {
            return Err(format!(
                "{name}={address}: the debugger listens on {HOST} only, so {host} is no address for it"
            ));
        }
        if let Some(port) = port {
            let port = Some(port).filter(|p| digits(p));
            self.port = Some(port.and_then(|p| p.parse().ok()).ok_or_else(bad)?);
        }
        Ok(())
    }

    /// The options; `None` with no `--inspect` and no `--inspect-brk`.
    pub(crate) fn options(self) -> Option<InspectOptions> {
        self.on.then(|| InspectOptions {
            brk: self.brk,
            port: self.port.unwrap_or(PORT),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Option<InspectOptions>, String> {
        let mut flags = Flags::default();
        for a in args {
            flags.take(a).unwrap_or(Err(String::new()))?;
        }
        Ok(flags.options())
    }

    #[test]
    fn addresses() {
        let at = |brk, port| Ok(Some(InspectOptions { brk, port }));
        assert_eq!(read(&["--inspect"]), at(false, 9229));
        assert_eq!(read(&["--inspect-brk"]), at(true, 9229));
        assert_eq!(read(&["--inspect=0"]), at(false, 0));
        assert_eq!(read(&["--inspect-brk=8000"]), at(true, 8000));
        assert_eq!(read(&["--inspect=127.0.0.1"]), at(false, 9229));
        assert_eq!(read(&["--inspect=127.0.0.1:80"]), at(false, 80));
        assert_eq!(read(&["--inspect=localhost:0"]), at(false, 0));
        // No other address, whatever it means.
        for host in [
            "0.0.0.0",
            "0.0.0.0:9229",
            "0:80",
            "::",
            "[::]:80",
            "[::1]",
            "::1",
            "127.0.0.2",
            "127.1",
            "a",
            "a:80",
        ] {
            for flag in ["--inspect", "--inspect-brk", "--inspect-port"] {
                let why = read(&[&format!("{flag}={host}")]).err().unwrap_or_default();
                assert!(why.contains("listens on 127.0.0.1 only"), "{why}");
            }
        }
        // `--inspect-port` alone starts nothing; the last address wins.
        assert_eq!(read(&["--inspect-port=0"]), Ok(None));
        for args in [
            ["--inspect-port=0", "--inspect"],
            ["--inspect", "--inspect-port=0"],
            ["--inspect=1", "--inspect-port=0"],
        ] {
            assert_eq!(read(&args), at(false, 0), "{args:?}");
        }
        for bad in [
            "--inspect=",
            "--inspect=65536",
            "--inspect=:80",
            "--inspect=localhost:",
            "--inspect=localhost:x",
            "--inspect=127.0.0.1:+1",
            "--inspect-port",
        ] {
            assert!(read(&[bad]).is_err(), "{bad}");
        }
        for other in ["--inspector", "--inspect-wait", "--insp", "-i"] {
            assert_eq!(Flags::default().take(other), None, "{other}");
        }
    }
}

//! Two engines talk to each other with no socket: versions, suites, names, sessions, errors.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use ep9_tls::pki::{self, Purpose, Store};
use ep9_tls::{
    Answer, ClientOpts, Context, Event, ExportError, Sealed, Sink, Spec, TlsEngine, TlsError,
    Versions, ciphers,
};

fn file(name: &str) -> Vec<u8> {
    let root = env!("CARGO_MANIFEST_DIR");
    std::fs::read(format!("{root}/../ep9_rt/tests/e2e/tls/keys/{name}")).unwrap()
}

fn spec(names: &[&str]) -> Spec {
    let mut s = Spec::default();
    for n in names {
        s.add_cert(&file(&format!("{n}.crt"))).unwrap();
        s.add_key(pki::private_key_pkcs8(&file(&format!("{n}.key")), None).unwrap())
            .unwrap();
    }
    s
}

/// One side with its buffers.
struct Side {
    e: TlsEngine,
    plain: Vec<u8>,
    out: Sealed,
    events: VecDeque<(usize, Event)>,
    log: Vec<String>,
}

impl Side {
    fn new(e: TlsEngine) -> Side {
        Side {
            e,
            plain: Vec::new(),
            out: Sealed::default(),
            events: VecDeque::new(),
            log: Vec::new(),
        }
    }

    fn with(&mut self, f: impl FnOnce(&mut TlsEngine, &mut Sink<'_>)) {
        let mut sink = Sink {
            plain: &mut self.plain,
            out: &mut self.out,
            events: &mut self.events,
        };
        f(&mut self.e, &mut sink);
    }

    /// Takes bytes in steps of `step`.
    fn take(&mut self, bytes: &[u8], step: usize) {
        for part in bytes.chunks(step) {
            let mut wire = [self.e.rest(), part].concat();
            self.with(|e, sink| e.feed(&mut wire, sink));
        }
    }
}

struct Pair {
    client: Side,
    server: Side,
    tokens: Vec<[u8; 32]>,
    stored: Vec<(Vec<u8>, Vec<u8>)>,
    hangs_up: bool,
}

struct Run<'a> {
    client: &'a Rc<Context>,
    server: &'a Rc<Context>,
    opts: ClientOpts<'a>,
    answer: fn(&mut Answer<'_>),
    step: usize,
    /// The server ends its side as soon as the handshake is over.
    hangs_up: bool,
}

impl<'a> Run<'a> {
    fn of(client: &'a Rc<Context>, server: &'a Rc<Context>) -> Run<'a> {
        Run {
            client,
            server,
            opts: ClientOpts {
                name: "localhost",
                ..ClientOpts::default()
            },
            answer: |_| {},
            step: 1 << 20,
            hangs_up: false,
        }
    }

    fn go(self) -> Pair {
        let mut p = Pair {
            client: Side::new(TlsEngine::client()),
            server: Side::new(TlsEngine::server()),
            tokens: Vec::new(),
            stored: Vec::new(),
            hangs_up: self.hangs_up,
        };
        let (context, opts) = (self.client, self.opts);
        p.client.with(|e, sink| e.start(context, opts, sink));
        p.pump(self.step, |e, sink| {
            let mut a = Answer {
                first: self.server,
                context: self.server,
                protocol: None,
                session: None,
                keeps_sessions: false,
                ocsp: None,
                asks_cert: false,
                needs_cert: false,
                wants_keylog: false,
            };
            (self.answer)(&mut a);
            e.answer(a, sink);
        });
        p
    }
}

impl Pair {
    /// Moves bytes until both sides are quiet.
    fn pump(&mut self, step: usize, mut answer: impl FnMut(&mut TlsEngine, &mut Sink<'_>)) {
        loop {
            let up = self.client.out.filled().to_vec();
            self.client.out.clear();
            self.server.take(&up, step);
            self.events(&mut answer);
            let down = self.server.out.filled().to_vec();
            self.server.out.clear();
            self.client.take(&down, step);
            self.events(&mut answer);
            if up.is_empty() && down.is_empty() {
                break;
            }
        }
    }

    fn events(&mut self, answer: &mut impl FnMut(&mut TlsEngine, &mut Sink<'_>)) {
        for is_server in [true, false] {
            loop {
                let side = if is_server {
                    &mut self.server
                } else {
                    &mut self.client
                };
                let Some((at, e)) = side.events.pop_front() else {
                    break;
                };
                let text = match e {
                    Event::Hello => {
                        side.with(&mut *answer);
                        "hello".to_owned()
                    }
                    Event::Secure => {
                        if is_server && self.hangs_up {
                            side.e.close(&mut side.out);
                        }
                        "secure".to_owned()
                    }
                    Event::Session(t) => {
                        self.tokens.push(t);
                        "session".to_owned()
                    }
                    Event::Store(id, data) => {
                        self.stored.push((id, data));
                        "store".to_owned()
                    }
                    Event::Ocsp(a) => format!("ocsp {a:?}"),
                    Event::KeyLog(l) => {
                        format!(
                            "key {}",
                            String::from_utf8_lossy(&l).split(' ').next().unwrap()
                        )
                    }
                    Event::Cut => format!("cut at {at}"),
                    Event::Closed => format!("closed at {at}"),
                    Event::Failed(e) => e.code,
                };
                let side = if is_server {
                    &mut self.server
                } else {
                    &mut self.client
                };
                side.log.push(text);
            }
        }
    }

    fn quiet(&mut self) {
        self.pump(1 << 20, |_, _| panic!("no second ClientHello"));
    }

    fn logs(&self) -> (String, String) {
        (self.client.log.join(","), self.server.log.join(","))
    }
}

fn versions(mut s: Spec, min: u16, max: u16) -> Rc<Context> {
    s.versions = Versions { min, max };
    Context::new(s)
}

#[test]
fn handshake_data_and_end_in_steps_of_any_size() {
    for v in [0x0303, 0x0304] {
        for step in [1, 7, 100, 1 << 20] {
            let server = Context::new(spec(&["rsa"]));
            let client = versions(Spec::default(), v, v);
            let mut p = Run {
                step,
                ..Run::of(&client, &server)
            }
            .go();
            let suffix = if v == 0x0303 {
                "session,secure"
            } else {
                "secure,session,session"
            };
            assert_eq!(
                p.logs(),
                (suffix.into(), "hello,secure".into()),
                "{v:x} {step}"
            );
            let info = p.client.e.info();
            assert_eq!(
                info.protocol,
                if v == 0x0303 { "TLSv1.2" } else { "TLSv1.3" }
            );
            assert_eq!(
                info.suite.unwrap().name,
                p.server.e.info().suite.unwrap().name
            );
            assert!(!info.is_reused);
            // parts that are small, large, empty, and over the size of a record
            let big = (0..70_000u32).map(|i| (i * 7) as u8).collect::<Vec<u8>>();
            let parts: [&[u8]; 5] = [b"head", b"", &big, b"tail", &big[..20_000]];
            assert!(p.client.e.seal(&parts, &mut p.client.out));
            assert!(p.server.e.seal(&[b"answer"], &mut p.server.out));
            p.client.e.close(&mut p.client.out);
            p.pump(step, |_, _| ());
            let want = parts.concat();
            assert!(p.server.plain == want, "{v:x} {step}");
            assert_eq!(p.client.plain, b"answer");
            assert_eq!(
                p.server.log.last().unwrap(),
                &format!("closed at {}", want.len())
            );
            // the other side may still send
            assert!(p.server.e.seal(&[b"late"], &mut p.server.out));
            p.server.e.close(&mut p.server.out);
            p.quiet();
            assert_eq!(p.client.plain, b"answerlate");
            assert!(p.client.e.rest().is_empty() && p.server.e.rest().is_empty());
        }
    }
}

/// The end of the peer comes with the last record of the handshake: the client hears of both, in this order.
#[test]
fn a_server_that_ends_at_once() {
    for v in [0x0303, 0x0304] {
        for step in [1, 1 << 20] {
            let server = Context::new(spec(&["rsa"]));
            let client = versions(Spec::default(), v, v);
            let p = Run {
                step,
                hangs_up: true,
                ..Run::of(&client, &server)
            }
            .go();
            let (client, server) = p.logs();
            assert!(client.contains("secure") && client.ends_with("closed at 0"));
            assert_eq!(server, "hello,secure");
        }
    }
}

#[test]
fn the_hello_says_what_the_client_wants() {
    let server = Context::new(spec(&["rsa"]));
    let client = Context::new(Spec::default());
    let mut run = Run::of(&client, &server);
    run.opts.protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    run.answer = |a| a.protocol = Some(Some(b"http/1.1".to_vec()));
    let p = run.go();
    let h = p.server.e.hello().unwrap();
    assert_eq!(h.server_name, "localhost");
    assert_eq!(h.version, 0x0304);
    assert!(!h.has_ticket && !h.has_psk);
    assert_eq!(p.client.e.info().alpn.unwrap(), b"http/1.1");
    assert_eq!(p.server.e.info().alpn.unwrap(), b"http/1.1");
}

#[test]
fn errors_have_the_names_of_openssl_on_both_sides() {
    let code = |client: Spec, server: Spec, answer: fn(&mut Answer<'_>), protocols: bool| {
        let (client, server) = (Context::new(client), Context::new(server));
        let mut run = Run::of(&client, &server);
        run.answer = answer;
        if protocols {
            run.opts.protocols = vec![b"a".to_vec()];
        }
        run.go().logs()
    };
    let of = |f: fn(&mut Spec)| {
        let mut s = spec(&["rsa"]);
        f(&mut s);
        s
    };
    let small = of(|s| {
        s.suites_12 = ciphers::parse("ECDHE-RSA-AES128-GCM-SHA256").unwrap();
        s.versions.max = 0x0303;
    });
    let other = of(|s| {
        s.suites_12 = ciphers::parse("ECDHE-RSA-AES256-GCM-SHA384").unwrap();
        s.versions.max = 0x0303;
    });
    let (c, s) = code(small, other, |_| {}, false);
    assert_eq!(
        (&*c, &*s),
        (
            "ERR_SSL_SSLV3_ALERT_HANDSHAKE_FAILURE",
            "hello,ERR_SSL_NO_SHARED_CIPHER"
        )
    );

    let (c, s) = code(
        Spec::default(),
        spec(&["rsa"]),
        |a| a.protocol = Some(None),
        true,
    );
    assert_eq!(
        (&*c, &*s),
        (
            "ERR_SSL_TLSV1_ALERT_NO_APPLICATION_PROTOCOL",
            "hello,ERR_SSL_NO_APPLICATION_PROTOCOL"
        )
    );

    let needs: fn(&mut Answer<'_>) = |a| (a.asks_cert, a.needs_cert) = (true, true);
    let (c, s) = code(Spec::default(), spec(&["rsa"]), needs, false);
    assert!(c.starts_with("secure"), "{c}");
    assert!(
        c.ends_with("ERR_SSL_TLSV1_ALERT_CERTIFICATE_REQUIRED"),
        "{c}"
    );
    assert_eq!(s, "hello,ERR_SSL_PEER_DID_NOT_RETURN_A_CERTIFICATE");
    let (c, s) = code(
        of(|s| s.versions.max = 0x0303),
        Spec::default(),
        |_| {},
        false,
    );
    assert_eq!(
        (&*c, &*s),
        (
            "ERR_SSL_TLSV1_ALERT_INTERNAL_ERROR",
            "hello,ERR_SSL_NO_CERTIFICATE_SET"
        )
    );
    let mut old = Spec::default();
    old.versions.max = 0x0303;
    let (c, s) = code(old, spec(&["rsa"]), needs, false);
    assert_eq!(
        (&*c, &*s),
        (
            "ERR_SSL_SSLV3_ALERT_HANDSHAKE_FAILURE",
            "hello,ERR_SSL_PEER_DID_NOT_RETURN_A_CERTIFICATE"
        )
    );

    // a client that may use TLS 1.1 at most, and a server with TLS 1.3 only for a client with TLS 1.2
    let mut old = Spec::default();
    old.versions.max = 0x0302;
    let (c, s) = code(old, spec(&["rsa"]), |_| {}, false);
    assert_eq!(
        (&*c, &*s),
        (
            "ERR_SSL_TLSV1_ALERT_PROTOCOL_VERSION",
            "hello,ERR_SSL_UNSUPPORTED_PROTOCOL"
        )
    );
    let mut old = Spec::default();
    old.versions.max = 0x0303;
    let (c, s) = code(old, of(|s| s.versions.min = 0x0304), |_| {}, false);
    assert_eq!(
        (&*c, &*s),
        (
            "ERR_SSL_TLSV1_ALERT_PROTOCOL_VERSION",
            "hello,ERR_SSL_UNSUPPORTED_PROTOCOL"
        )
    );

    let schemes = |list: &str| {
        let mut s = spec(&["rsa"]);
        assert!(s.set_schemes(list));
        s
    };
    let (c, s) = code(
        schemes("RSA-PSS+SHA384"),
        schemes("ECDSA+SHA256"),
        |_| {},
        false,
    );
    assert_eq!(
        (&*c, &*s),
        (
            "ERR_SSL_SSLV3_ALERT_HANDSHAKE_FAILURE",
            "hello,ERR_SSL_NO_COMMON_SIGNATURE_ALGORITHMS"
        )
    );
}

#[test]
fn bytes_that_are_no_tls() {
    for (bytes, code) in [
        (&b"GET / HTTP/1.1\r\n\r\n"[..], "ERR_SSL_HTTP_REQUEST"),
        (
            b"CONNECT a:1 HTTP/1.1\r\n\r\n",
            "ERR_SSL_HTTPS_PROXY_REQUEST",
        ),
        (b"hello, hello", "ERR_SSL_WRONG_VERSION_NUMBER"),
        (&[0x16, 3, 1, 0, 5, 1, 0, 0, 1, 0], "ERR_SSL_DECODE_ERROR"),
        (
            &[0x16, 3, 1, 0, 4, 1, 1, 0, 0],
            "ERR_SSL_EXCESSIVE_MESSAGE_SIZE",
        ),
        (
            &[0x16, 3, 1, 0, 4, 2, 0, 0, 0],
            "ERR_SSL_UNEXPECTED_MESSAGE",
        ),
    ] {
        for step in [1, 100] {
            let mut s = Side::new(TlsEngine::server());
            s.take(bytes, step);
            let Some((0, Event::Failed(e))) = s.events.pop_front() else {
                panic!("{code}");
            };
            assert_eq!(e.code, code);
            assert!(s.e.is_dead());
        }
    }
    let client = Context::new(Spec::default());
    let mut c = Side::new(TlsEngine::client());
    c.with(|e, sink| e.start(&client, ClientOpts::default(), sink));
    c.take(b"HTTP/1.1 400 Bad Request\r\n\r\n", 100);
    let Some((_, Event::Failed(e))) = c.events.pop_front() else {
        panic!("no error");
    };
    assert_eq!(e.code, "ERR_SSL_WRONG_VERSION_NUMBER");
}

#[test]
fn a_session_is_used_again() {
    for v in [0x0303, 0x0304] {
        let server = Context::new(spec(&["rsa"]));
        let client = versions(Spec::default(), v, v);
        let first = Run::of(&client, &server).go();
        let token = *first.tokens.last().unwrap();
        // also by a client with another context
        let client = versions(Spec::default(), v, v);
        for _ in 0..2 {
            let mut run = Run::of(&client, &server);
            run.opts.session = Some(&token);
            let p = run.go();
            assert!(
                p.client.e.info().is_reused && p.server.e.info().is_reused,
                "{v:x}"
            );
            assert_eq!(p.client.e.peer().len(), 1);
        }
        // Resumed TLS 1.3 handshakes refill the pool with fresh tickets, so reusing the same token
        // succeeds 3+ times just like TLS 1.2.
        let mut run = Run::of(&client, &server);
        run.opts.session = Some(&token);
        assert!(run.go().client.e.info().is_reused, "{v:x}");
        // other keys, or another session context: a full handshake
        let p = Run::of(&client, &server).go();
        let token = *p.tokens.last().unwrap();
        server.change(|s| s.session_context = b"other".to_vec());
        let mut run = Run::of(&client, &server);
        run.opts.session = Some(&token);
        assert!(!run.go().client.e.info().is_reused);
        let mut run = Run::of(&client, &server);
        run.opts.session = Some(&[7; 32]);
        assert!(!run.go().client.e.info().is_reused);
    }
}

#[test]
fn a_server_gives_its_sessions_to_the_program() {
    let mut s = spec(&["rsa"]);
    s.has_tickets = false;
    let server = Context::new(s);
    let client = versions(Spec::default(), 0, 0x0303);
    let mut run = Run::of(&client, &server);
    run.answer = |a| a.keeps_sessions = true;
    let p = run.go();
    assert_eq!(
        p.logs(),
        ("session,secure".into(), "hello,store,secure".into())
    );
    let (id, data) = p.stored[0].clone();
    let token = p.tokens[0];
    thread_local! { static DATA: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) }; }
    for has in [true, false] {
        DATA.set(has.then(|| data.clone()));
        let mut run = Run::of(&client, &server);
        run.opts.session = Some(&token);
        run.answer = |a| (a.keeps_sessions, a.session) = (true, DATA.take());
        let p = run.go();
        assert_eq!(p.server.e.hello().unwrap().session_id, id);
        assert_eq!(p.server.e.info().is_reused, has);
    }
    // nobody listens: no session id, and no session
    let p = Run::of(&client, &server).go();
    assert_eq!(p.logs(), ("secure".into(), "hello,secure".into()));
}

#[test]
fn certificates_of_clients() {
    let mut store = Store::new();
    let ca = pki::certs_from_pem(&file("ca.crt")).unwrap();
    store.add(&ca[0]);
    let store = Arc::new(store);
    for v in [0x0303, 0x0304] {
        let mut s = spec(&["ec"]);
        s.add_cas(ca.clone());
        let server = Context::new(s);
        for name in ["client", "self", "v1"] {
            let client = versions(spec(&[name]), v, v);
            let mut run = Run::of(&client, &server);
            run.answer = |a| (a.asks_cert, a.needs_cert) = (true, true);
            let p = run.go();
            assert!(
                p.server.log.contains(&"secure".to_owned()),
                "{name} {:?}",
                p.logs()
            );
            let certs = p.server.e.peer();
            let leaf = pki::Cert::from_der(certs[0]).unwrap();
            let rest = certs[1..].iter().map(|c| pki::Cert::from_der(c).unwrap());
            let rest = rest.collect::<Vec<pki::Cert>>();
            let now = 1_800_000_000;
            let (verdict, _) = pki::verify(&store, &leaf, &rest, now, Purpose::Client);
            let want = if name == "self" {
                "DEPTH_ZERO_SELF_SIGNED_CERT"
            } else {
                "OK"
            };
            assert_eq!(verdict.name, want, "{name}");
        }
        // asked, and there is none
        let client = versions(Spec::default(), v, v);
        let mut run = Run::of(&client, &server);
        run.answer = |a| a.asks_cert = true;
        let p = run.go();
        assert!(p.server.e.is_open() && p.server.e.peer().is_empty());
    }
}

#[test]
fn verdicts_of_chains() {
    let now = 1_800_000_000;
    let one = |n: &str| pki::certs_from_pem(&file(n)).unwrap().remove(0);
    let ca = one("ca.crt");
    let mut store = Store::new();
    store.add(&ca);
    for (name, trusted, want) in [
        ("rsa.crt", true, "OK"),
        ("rsa.crt", false, "UNABLE_TO_VERIFY_LEAF_SIGNATURE"),
        ("expired.crt", true, "CERT_HAS_EXPIRED"),
        ("self.crt", true, "DEPTH_ZERO_SELF_SIGNED_CERT"),
        ("v1.crt", true, "OK"),
    ] {
        let empty = Store::new();
        let store = if trusted { &store } else { &empty };
        let (v, chain) = pki::verify(store, &one(name), &[], now, Purpose::Server);
        assert_eq!(v.name, want, "{name}");
        assert_eq!(chain[0], one(name));
    }
    let (v, _) = pki::verify(&Store::new(), &one("rsa.crt"), &[ca], now, Purpose::Server);
    assert_eq!(v.name, "SELF_SIGNED_CERT_IN_CHAIN");
    let names = one("rsa.crt").subject_alt_name().unwrap().unwrap();
    assert_eq!(
        String::from_utf8(names).unwrap(),
        "DNS:localhost, DNS:*.ep9.example, IP Address:127.0.0.1, IP Address:0:0:0:0:0:0:0:1, \
         URI:https://ep9.example/a"
    );
}

#[test]
fn keys_in_every_form() {
    let wrong = pki::private_key_pkcs8(&file("ec-locked.key"), Some(b"wrong"))
        .err()
        .unwrap();
    assert!(wrong.code.contains("BAD_DECRYPT"), "{wrong:?}");
    let none = pki::private_key_pkcs8(&file("ec-locked.key"), None)
        .err()
        .unwrap();
    assert!(none.code.contains("BAD_PASSWORD_READ"), "{none:?}");
    let good = pki::private_key_pkcs8(&file("ec-locked.key"), Some(b"secret")).unwrap();
    assert!(good == pki::private_key_pkcs8(&file("ec.key"), None).unwrap());
    let p = pki::pkcs12(&file("rsa.pfx"), Some(b"secret")).unwrap();
    assert_eq!(p.chain.len(), 1);
    let mut s = Spec::default();
    s.add_key(p.key.unwrap()).unwrap();
    s.add_certs(vec![p.cert.unwrap()]).unwrap();
    assert!(s.has_identity());
    assert!(pki::pkcs12(&file("rsa.pfx"), Some(b"no")).is_err());
    let none = pki::certs_from_pem(b"nothing").err().unwrap();
    assert_eq!(&*none.code, "ERR_OSSL_PEM_NO_START_LINE");
    // the key of another certificate
    let mut s = Spec::default();
    s.add_cert(&file("ec.crt")).unwrap();
    let e = s
        .add_key(pki::private_key_pkcs8(&file("client.key"), None).unwrap())
        .err()
        .unwrap();
    assert_eq!(&*e.code, "ERR_OSSL_X509_KEY_VALUES_MISMATCH");
}

#[test]
fn two_certificates_and_the_suite_chooses() {
    let server = Context::new(spec(&["rsa", "ec"]));
    for (list, leaf) in [("aECDSA", "ec.crt"), ("aRSA", "rsa.crt")] {
        let mut s = Spec::default();
        s.suites_12 = ciphers::parse(list).unwrap();
        let client = versions(s, 0, 0x0303);
        let p = Run::of(&client, &server).go();
        assert!(p.client.e.is_open(), "{:?}", p.logs());
        assert_eq!(
            p.client.e.peer()[0],
            pki::certs_from_pem(&file(leaf)).unwrap()[0].der()
        );
    }
}

#[test]
fn both_sides_export_the_same_bytes() {
    for v in [0x0303, 0x0304] {
        for list in ["AES128", "AES256"] {
            let mut s = Spec::default();
            s.suites_12 = ciphers::parse(list).unwrap();
            s.suites_13 = ciphers::parse_13(if list == "AES128" {
                "TLS_AES_128_GCM_SHA256"
            } else {
                "TLS_AES_256_GCM_SHA384"
            })
            .unwrap();
            let client = versions(s, v, v);
            let server = Context::new(spec(&["rsa"]));
            let p = Run::of(&client, &server).go();
            for context in [None, Some(&b""[..]), Some(b"context")] {
                let a = p.client.e.export(b"label", context, 100).unwrap();
                let b = p.server.e.export(b"label", context, 100).unwrap();
                assert_eq!(&*a, &*b);
                assert_ne!(&*a, &[0; 100]);
            }
        }
    }
}

#[test]
fn key_log_and_ocsp() {
    let client = Context::new(Spec::default());
    let server = Context::new(spec(&["rsa"]));
    let mut run = Run::of(&client, &server);
    (run.opts.wants_keylog, run.opts.wants_ocsp) = (true, true);
    run.answer = |a| (a.wants_keylog, a.ocsp) = (true, Some(vec![1, 2, 3]));
    let p = run.go();
    assert!(p.server.e.hello().unwrap().asks_ocsp);
    let keys = "key CLIENT_HANDSHAKE_TRAFFIC_SECRET,key SERVER_HANDSHAKE_TRAFFIC_SECRET,";
    let (c, s) = p.logs();
    assert!(c.starts_with(keys), "{c}");
    assert!(c.contains(",ocsp Some([1, 2, 3]),secure"), "{c}");
    assert!(s.starts_with(&format!("hello,{keys}")), "{s}");
}

#[test]
fn suites_that_rustls_does_not_have() {
    // (a static RSA key: a list that is good in OpenSSL)
    let of = |has_list: bool, is_12: bool| {
        let mut s = spec(&["rsa"]);
        if has_list {
            s.suites_12 = ciphers::parse("AES256-GCM-SHA384").unwrap();
        }
        if is_12 {
            s.versions.max = 0x0303;
        }
        Context::new(s)
    };
    let logs = |client: bool, server: bool, is_12: bool| {
        Run::of(&of(client, is_12), &of(server, is_12)).go().logs()
    };
    for (client, server) in [(true, false), (false, true), (true, true)] {
        let (c, s) = logs(client, server, false);
        assert!(c.contains("secure") && s.contains("secure"), "{c} | {s}");
    }
    assert_eq!(logs(true, false, true).0, "ERR_SSL_NO_CIPHERS_AVAILABLE");
    let (c, s) = logs(false, true, true);
    assert_eq!(s, "hello,ERR_SSL_NO_SHARED_CIPHER");
    assert_eq!(c, "ERR_SSL_SSLV3_ALERT_HANDSHAKE_FAILURE");
}

/// A record that is not full ends a chunk, as in node; full ones come together.
#[test]
fn short_records_are_chunks_of_their_own() {
    let context = Context::new(spec(&["rsa"]));
    let mut p = Run::of(&context, &context).go();
    let full = vec![7u8; 1 << 14];
    for part in [b"one" as &[u8], b"two", &full, &full, b"end"] {
        let side = &mut p.client;
        assert!(side.e.seal(&[part], &mut side.out));
    }
    p.server.log.clear();
    p.quiet();
    assert_eq!(p.logs().1, "cut at 3,cut at 6");
    assert_eq!(p.server.plain.len(), 6 + (1 << 15) + 3);
}

#[test]
fn cipher_strings() {
    let names = |list: &str| {
        let ids = ciphers::parse(list).map_err(|e| e.reason)?;
        let names = ids.iter().map(|id| ciphers::by_id(*id).unwrap().name);
        Ok::<String, String>(names.collect::<Vec<&str>>().join(" "))
    };
    assert_eq!(names("DEFAULT").unwrap().split(' ').count(), 6);
    assert_eq!(
        names("aRSA+AESGCM:!AES256").unwrap(),
        "ECDHE-RSA-AES128-GCM-SHA256"
    );
    assert_eq!(
        names("ECDHE-RSA-AES128-GCM-SHA256:HIGH:!ECDSA:-CHACHA20").unwrap(),
        "ECDHE-RSA-AES128-GCM-SHA256 ECDHE-RSA-AES256-GCM-SHA384"
    );
    assert_eq!(
        names("aRSA:+AES256").unwrap(),
        "ECDHE-RSA-CHACHA20-POLY1305 ECDHE-RSA-AES128-GCM-SHA256 ECDHE-RSA-AES256-GCM-SHA384"
    );
    // (good in OpenSSL, and nothing that rustls has: no suite of TLS 1.2, and no error)
    for list in ["AES256-GCM-SHA384", "kRSA", "PSK+HIGH", "FOO:AES128-SHA"] {
        assert_eq!(names(list).unwrap(), "", "{list}");
    }
    // (words of old lists: `ECDH` and `DH` are `ECDHE` and `DHE`)
    assert_eq!(
        names("ECDH+AESGCM:DH+AESGCM:ECDH+AES256:!aNULL:!MD5"),
        names("ECDHE+AESGCM")
    );
    for list in [
        "FOO",
        "aes256-sha",
        "RC4",
        "!ALL",
        "",
        "DES-CBC-SHA",
        "ALL:!ALL",
        "ECDHE-RSA-AES128-GCM-SHA256:!aRSA",
    ] {
        assert_eq!(names(list).unwrap_err(), "NO_CIPHER_MATCH", "{list}");
    }
    assert_eq!(names("DEFAULT:@SECLEVEL=0"), names("DEFAULT"));
    assert_eq!(names("DEFAULT:@SECLEVEL=3").unwrap_err(), "INVALID_COMMAND");
    assert_eq!(
        ciphers::parse_13("TLS_not_a_cipher").unwrap_err().code,
        "ERR_SSL_NO_CIPHER_MATCH"
    );
}

#[test]
fn a_list_of_authorities_with_a_broken_block() {
    let good = file("ca.crt");
    let broken = b"-----BEGIN CERTIFICATE-----\nvalid cert content\n-----END CERTIFICATE-----\n";
    let read = |parts: &[&[u8]]| {
        let (certs, e) = pki::roots_from_pem(&parts.concat());
        let e = e.map(|e| (e.code, e.stack.len()));
        (certs.len(), e)
    };
    // (the code that node expects of BoringSSL, in its test of `setDefaultCACertificates`)
    let bad = || Some(("ERR_OSSL_PEM_ASN.1_ENCODING_ROUTINES".into(), 0));
    assert_eq!(read(&[&good]), (1, None));
    assert_eq!(read(&[&good, b"\nwords\n", &good]), (2, None));
    assert_eq!(read(&[]), (0, None));
    assert_eq!(read(&[b"words"]), (0, None));
    assert_eq!(read(&[&good, broken, &good]), (1, bad()));
    assert_eq!(read(&[broken]), (0, bad()));
}

#[test]
fn the_roots_of_node() {
    let all = ep9_tls::bundled().collect::<Vec<&[u8]>>();
    assert_eq!(all.len(), 118);
    for der in all {
        let pem = ep9_tls::to_pem(der, 72);
        assert_eq!(pki::certs_from_pem(pem.as_bytes()).unwrap()[0].der(), der);
    }
}

// ---- what an attacker tries ------------------------------------------------------------------------------------------------

/// `client` against a server whose program chose another context for the name.
fn with_name(first: Spec, chosen: Spec, client: Spec) -> Pair {
    thread_local! { static CHOSEN: std::cell::RefCell<Option<Rc<Context>>> = const { std::cell::RefCell::new(None) }; }
    let (first, client) = (Context::new(first), Context::new(client));
    CHOSEN.set(Some(Context::new(chosen)));
    let mut run = Run::of(&client, &first);
    run.answer = |a| {
        // (the answer borrows its contexts: this one lives as long as the program)
        let chosen = CHOSEN.take().unwrap();
        a.context = Box::leak(Box::new(chosen));
    };
    run.go()
}

/// The context for a name gives its certificate. What the server was set up with stays: else a name with a context of
/// its own would bring back the versions and the suites that the program had turned off.
#[test]
fn a_context_for_a_name_makes_no_server_weaker() {
    let of = |name: &str, f: fn(&mut Spec)| {
        let mut s = spec(&[name]);
        f(&mut s);
        s
    };
    let old = || {
        let mut s = Spec::default();
        s.versions.max = 0x0303;
        s
    };
    let refused = |p: &Pair| (p.server.log.last().unwrap().clone(), p.server.e.is_dead());

    let p = with_name(of("rsa", |s| s.versions.min = 0x0304), spec(&["ec"]), old());
    let why = "ERR_SSL_UNSUPPORTED_PROTOCOL".to_owned();
    assert_eq!(refused(&p), (why, true));

    // the versions, the suites and the groups of the first one, and the certificate of the other one
    let small = |s: &mut Spec| {
        s.suites_12 = ciphers::parse("ECDHE+AES128").unwrap();
        s.versions.max = 0x0303;
        assert!(s.set_groups("P-384"));
    };
    let p = with_name(of("rsa", small), spec(&["ec"]), Spec::default());
    let info = p.client.e.info();
    assert_eq!(info.protocol, "TLSv1.2");
    assert_eq!(info.suite.unwrap().name, "ECDHE-ECDSA-AES128-GCM-SHA256");
    assert_eq!(ciphers::group_name(info.group.unwrap()), "secp384r1");
    let leaf = &pki::certs_from_pem(&file("ec.crt")).unwrap()[0];
    assert_eq!(p.client.e.peer()[0], leaf.der());

    // and nothing of the other one counts
    let p = with_name(spec(&["rsa"]), of("ec", |s| s.versions.min = 0x0304), old());
    assert_eq!(p.client.e.info().protocol, "TLSv1.2");

    // the signature schemes too
    let only = |s: &mut Spec| assert!(s.set_schemes("RSA-PSS+SHA256"));
    let p = with_name(of("rsa", only), spec(&["ec"]), Spec::default());
    assert!(refused(&p).1, "{:?}", p.logs());

    // a context with no certificate changes nothing
    let p = with_name(spec(&["rsa"]), Spec::default(), Spec::default());
    let leaf = &pki::certs_from_pem(&file("rsa.crt")).unwrap()[0];
    assert_eq!(p.client.e.peer()[0], leaf.der());
}

/// The group of the key exchange is the one of OpenSSL: X25519 for a client that has it, and with TLS 1.3 one that the
/// client has sent a key for. rustls alone takes P-384 before it, which needs one more round trip and a lot of time.
#[test]
fn the_group_is_one_that_the_client_sent_a_key_for() {
    for (server, client, twelve, thirteen) in [
        ("auto", "auto", "X25519", "X25519MLKEM768"),
        ("auto", "X25519:P-256:P-384", "X25519", "X25519"),
        ("auto", "P-256:P-384:X25519", "X25519", "prime256v1"),
        ("auto", "P-384:P-256", "prime256v1", "prime256v1"),
        ("auto", "P-384", "secp384r1", "secp384r1"),
        ("P-384:X25519", "auto", "secp384r1", "X25519"),
        ("P-384:X25519", "P-256:P-384", "secp384r1", "secp384r1"),
    ] {
        for (v, want) in [(0x0303, twelve), (0x0304, thirteen)] {
            let mut s = spec(&["rsa"]);
            s.own_order = true;
            assert!(s.set_groups(server));
            let mut c = Spec::default();
            assert!(c.set_groups(client));
            let p = Run::of(&versions(c, v, v), &Context::new(s)).go();
            let group = p.client.e.info().group.map(ciphers::group_name);
            assert_eq!(group, Some(want), "{server} {client} {v:x} {:?}", p.logs());
        }
    }
}

/// A change of the first context counts for the next connection, also when the other one has a config already.
#[test]
fn a_change_of_the_first_context_is_seen() {
    let (first, chosen) = (Context::new(spec(&["rsa"])), Context::new(spec(&["ec"])));
    let client = Context::new(Spec::default());
    thread_local! { static CHOSEN: std::cell::RefCell<Option<Rc<Context>>> = const { std::cell::RefCell::new(None) }; }
    for want in [
        "TLS_AES_256_GCM_SHA384",
        "TLS_AES_128_GCM_SHA256",
        "TLS_CHACHA20_POLY1305_SHA256",
    ] {
        first.change(|s| s.suites_13 = ciphers::parse_13(want).unwrap());
        for _ in 0..2 {
            CHOSEN.set(Some(Rc::clone(&chosen)));
            let mut run = Run::of(&client, &first);
            run.answer = |a| a.context = Box::leak(Box::new(CHOSEN.take().unwrap()));
            assert_eq!(run.go().server.e.info().suite.unwrap().name, want);
        }
    }
}

/// A client of TLS 1.2 that says "this is my second try" (`TLS_FALLBACK_SCSV`): a server that has TLS 1.3 refuses it.
#[test]
fn a_second_try_with_an_older_version() {
    for (client, server, want) in [
        (0x0303, 0, "ERR_SSL_INAPPROPRIATE_FALLBACK"),
        (0x0303, 0x0303, "answer"),
        (0, 0, "answer"),
    ] {
        let mut s = Spec::default();
        s.versions.max = client;
        let context = Context::new(s);
        let mut c = Side::new(TlsEngine::client());
        c.with(|e, sink| e.start(&context, ClientOpts::default(), sink));
        // (the last suite of its list is "I know about renegotiation", 0x00ff, if it has TLS 1.2)
        let mut wire = c.out.filled().to_vec();
        let at = 5 + 4 + 2 + 32;
        let at = at + 1 + usize::from(wire[at]);
        let end = at + 2 + usize::from(u16::from_be_bytes([wire[at], wire[at + 1]]));
        assert_eq!(wire[end - 2..end], [0, 0xff]);
        wire[end - 2..end].copy_from_slice(&[0x56, 0]);
        let mut s = spec(&["rsa"]);
        s.versions.max = server;
        let context = Context::new(s);
        let mut s = Side::new(TlsEngine::server());
        s.take(&wire, 1 << 20);
        s.events.clear();
        let a = Answer {
            first: &context,
            context: &context,
            protocol: None,
            session: None,
            keeps_sessions: false,
            ocsp: None,
            asks_cert: false,
            needs_cert: false,
            wants_keylog: false,
        };
        s.with(|e, sink| e.answer(a, sink));
        let code = match s.events.front() {
            Some((_, Event::Failed(e))) => e.code.as_str(),
            _ => "answer",
        };
        assert_eq!(code, want);
        if code != "answer" {
            assert_eq!(s.out.filled(), [0x15, 3, 3, 0, 2, 2, 86]);
        }
    }
}

/// The bytes of a ClientHello in records with `size` bytes each.
fn hello_in_records(size: usize) -> Vec<u8> {
    let mut c = Side::new(TlsEngine::client());
    let context = Context::new(Spec::default());
    c.with(|e, sink| e.start(&context, ClientOpts::default(), sink));
    cut(c.out.filled(), size)
}

/// Each record of `wire` in records with `size` bytes at most.
fn cut(mut wire: &[u8], size: usize) -> Vec<u8> {
    let mut all = Vec::new();
    while let Some((head, rest)) = wire.split_first_chunk::<5>() {
        let (body, rest) = rest.split_at(usize::from(u16::from_be_bytes([head[3], head[4]])));
        for part in body.chunks(size) {
            all.extend_from_slice(&head[..3]);
            all.extend_from_slice(&(part.len() as u16).to_be_bytes());
            all.extend_from_slice(part);
        }
        wire = rest;
    }
    all
}

#[test]
fn a_client_cannot_send_a_hello_for_ever() {
    // (small records are good)
    for size in [1, 50] {
        let mut s = Side::new(TlsEngine::server());
        s.take(&hello_in_records(size), 1 << 20);
        assert!(matches!(s.events[0].1, Event::Hello));
    }
    let code = |s: &Side| match &s.events[0].1 {
        Event::Failed(e) => e.code.clone(),
        e => format!("{e:?}"),
    };
    // a record with nothing in it
    for wire in [
        [&[0x16, 3, 1, 0, 0][..], &hello_in_records(1 << 14)].concat(),
        [&hello_in_records(1 << 14)[..40], &[0x16, 3, 1, 0, 0]].concat(),
    ] {
        let mut s = Side::new(TlsEngine::server());
        let wire = if wire[4] == 0 {
            wire
        } else {
            // (the first 35 bytes of the message in a record of their own)
            let mut w = wire;
            (w[3], w[4]) = (0, 35);
            w
        };
        s.take(&wire, 1 << 20);
        assert_eq!(code(&s), "ERR_SSL_RECORD_TOO_SMALL");
        assert_eq!(s.out.filled(), [0x15, 3, 3, 0, 2, 2, 10]);
    }
    // a long message in records of one byte: the end comes long before the end of the message
    let mut s = Side::new(TlsEngine::server());
    let message = [&[1, 0, 0xff, 0xf0][..], &[0; 0xfff0]].concat();
    let wire = message.iter().flat_map(|b| [0x16, 3, 1, 0, 1, *b]);
    let wire = wire.collect::<Vec<u8>>();
    let mut at = 0;
    while s.events.is_empty() {
        s.take(&wire[at..at + 6000], 6000);
        at += 6000;
        assert!(s.e.rest().len() <= at && at < 90_000, "{at}");
    }
    assert_eq!(code(&s), "ERR_SSL_EXCESSIVE_MESSAGE_SIZE");
}

/// The bytes that come while the program thinks about the ClientHello are added to the ones that wait, and read later.
#[test]
fn bytes_in_front_of_the_answer() {
    let mut s = Side::new(TlsEngine::server());
    assert!(!s.e.holds() && !s.e.hold(b"x"));
    let hello = hello_in_records(1 << 14);
    s.take(&hello, 1 << 20);
    assert!(s.e.holds());
    for _ in 0..3 {
        assert!(s.e.hold(b"more"));
    }
    assert_eq!(s.e.rest(), [&hello[..], b"moremoremore"].concat());
    let context = Context::new(spec(&["rsa"]));
    s.with(|e, sink| {
        let a = Answer {
            first: &context,
            context: &context,
            protocol: None,
            session: None,
            keeps_sessions: false,
            ocsp: None,
            asks_cert: false,
            needs_cert: false,
            wants_keylog: false,
        };
        e.answer(a, sink);
    });
    // (they are no record)
    let Some((_, Event::Failed(e))) = s.events.pop_back() else {
        panic!("no error");
    };
    assert_eq!(e.code, "ERR_SSL_WRONG_VERSION_NUMBER");
    assert!(!s.e.holds() && s.e.rest().is_empty());
}

/// A session that the program keeps is good for the same `sessionIdContext` and for `sessionTimeout` seconds.
#[test]
fn a_session_of_the_program_has_bounds() {
    thread_local! { static DATA: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) }; }
    let of = |context: &[u8]| {
        let mut s = spec(&["rsa"]);
        s.has_tickets = false;
        s.session_context = context.to_vec();
        Context::new(s)
    };
    let client = versions(Spec::default(), 0, 0x0303);
    let (one, other) = (of(b"one"), of(b"other"));
    let mut run = Run::of(&client, &one);
    run.answer = |a| a.keeps_sessions = true;
    let p = run.go();
    let (data, token) = (p.stored[0].1.clone(), p.tokens[0]);
    let is_reused = |server: &Rc<Context>, data: &[u8]| {
        DATA.set(Some(data.to_vec()));
        let mut run = Run::of(&client, server);
        run.opts.session = Some(&token);
        run.answer = |a| (a.keeps_sessions, a.session) = (true, DATA.take());
        let p = run.go();
        assert!(p.server.e.is_open() && p.client.e.is_open());
        p.server.e.info().is_reused
    };
    assert!(is_reused(&one, &data));
    assert!(!is_reused(&other, &data));
    // the time when it was made stands behind the first byte: one that is 200, and one that is 302 seconds old
    let older = |by: u64| {
        let mut data = data.clone();
        let made = u64::from_be_bytes(data[1..9].try_into().unwrap());
        data[1..9].copy_from_slice(&(made - by).to_be_bytes());
        data
    };
    assert!(is_reused(&one, &older(200)));
    assert!(!is_reused(&one, &older(302)));
    // what is no session at all
    for bad in [&b""[..], b"x", &data[..9], &data[..20], &[1; 200]] {
        assert!(!is_reused(&one, bad));
    }
}

/// The security level of OpenSSL: a chain with SHA-1 or with a short key in it is good at level 0 only.
#[test]
fn weak_chains() {
    let now = 1_800_000_000;
    let mut store = Store::new();
    store.add(&pki::certs_from_pem(&file("ca.crt")).unwrap()[0]);
    let verdict = |name: &str, level: u8| {
        let certs = pki::certs_from_pem(&file(name)).unwrap();
        let (v, chain) = pki::verify(&store, &certs[0], &certs[1..], now, Purpose::Server);
        let v = ep9_tls::weigh(v, &chain, level);
        (v.code, v.name, v.depth)
    };
    for (name, one, two) in [
        ("rsa.crt", 0, 0),
        ("sha1.crt", 68, 68),
        ("small.crt", 0, 67),
        // (an error that OpenSSL finds later stays)
        ("expired.crt", 10, 10),
    ] {
        assert_eq!(
            verdict(name, 0).0,
            if name == "expired.crt" { 10 } else { 0 }
        );
        assert_eq!(verdict(name, 1).0, one, "{name}");
        assert_eq!(verdict(name, 2).0, two, "{name}");
    }
    // (in the year 2200 it is too old as well, and OpenSSL sees that after the hash)
    let certs = pki::certs_from_pem(&file("sha1.crt")).unwrap();
    let (v, chain) = pki::verify(&store, &certs[0], &[], 7_258_118_400, Purpose::Server);
    assert_eq!(ep9_tls::weigh(v, &chain, 2).name, "CERT_HAS_EXPIRED");
    assert_eq!(verdict("sha1.crt", 2), (68, "UNSPECIFIED", 0));
    assert_eq!(verdict("small.crt", 2), (67, "UNSPECIFIED", 1));
    assert_eq!(Spec::default().level, 2);
    assert_eq!(ciphers::level("DEFAULT:@SECLEVEL=0"), Some(0));
    assert_eq!(ciphers::level("DEFAULT"), None);
}

/// `cert` with a broken block behind the first one: a server would send a part of its chain, and nobody would know.
#[test]
fn a_chain_with_a_broken_block() {
    let good = file("small.crt");
    let broken = b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    // (its authority has a short key: too short for the level 2)
    let at = |level: u8, pem: &[u8]| {
        let mut s = Spec::default();
        s.level = level;
        s.add_cert(pem).map_err(|e| e.code)
    };
    assert_eq!(&*at(2, &good).unwrap_err(), "ERR_SSL_CA_KEY_TOO_SMALL");
    let add = |pem: &[u8]| at(1, pem);
    assert_eq!(add(&good), Ok(()));
    assert_eq!(add(&[&good[..], b"some words\n"].concat()), Ok(()));
    let cut = add(&good[..good.len() - 60]).unwrap_err();
    assert!(cut.starts_with("ERR_OSSL_PEM_"), "{cut}");
    assert!(add(&[&good[..], broken].concat()).is_err());
    // (`ca` of node takes what it can read)
    let all = pki::certs_from_pem(&[&good[..], broken].concat()).unwrap();
    assert_eq!(all.len(), 2);
}

/// A peer may cut its messages into records of any size. The keying material must be the same for both sides then too.
#[test]
fn messages_in_small_records() {
    let client = versions(Spec::default(), 0x0303, 0x0303);
    let server = Context::new(spec(&["rsa"]));
    for size in [1, 3, 20, 40] {
        let (mut c, mut s) = (
            Side::new(TlsEngine::client()),
            Side::new(TlsEngine::server()),
        );
        c.with(|e, sink| e.start(&client, ClientOpts::default(), sink));
        s.take(&cut(c.out.filled(), size), 1 << 20);
        c.out.clear();
        s.with(|e, sink| {
            let a = Answer {
                first: &server,
                context: &server,
                protocol: None,
                session: None,
                keeps_sessions: false,
                ocsp: None,
                asks_cert: false,
                needs_cert: false,
                wants_keylog: false,
            };
            e.answer(a, sink);
        });
        c.take(&cut(s.out.filled(), size), 1 << 20);
        s.out.clear();
        s.take(c.out.filled(), 1 << 20);
        c.out.clear();
        c.take(s.out.filled(), 1 << 20);
        assert!(c.e.is_open() && s.e.is_open(), "{size}");
        let a = c.e.export(b"label", None, 40).unwrap();
        let b = s.e.export(b"label", None, 40).unwrap();
        assert_eq!(&*a, &*b, "{size}");
    }
}

/// The last message of the handshake and a broken record come in one read: the program hears of both, and can still ask
/// who the peer was.
#[test]
fn a_broken_record_behind_the_handshake() {
    let server = Context::new(spec(&["rsa"]));
    let client = versions(Spec::default(), 0x0304, 0x0304);
    let (mut c, mut s) = (
        Side::new(TlsEngine::client()),
        Side::new(TlsEngine::server()),
    );
    c.with(|e, sink| e.start(&client, ClientOpts::default(), sink));
    s.take(c.out.filled(), 1 << 20);
    c.out.clear();
    s.with(|e, sink| {
        let a = Answer {
            first: &server,
            context: &server,
            protocol: None,
            session: None,
            keeps_sessions: false,
            ocsp: None,
            asks_cert: false,
            needs_cert: false,
            wants_keylog: false,
        };
        e.answer(a, sink);
    });
    s.events.clear();
    let broken = [&[0x17, 3, 3, 0, 40][..], &[9; 40]].concat();
    c.take(s.out.filled(), 1 << 20);
    s.out.clear();
    s.take(&[c.out.filled(), &broken].concat(), 1 << 20);
    let events = s.events.iter().map(|(_, e)| match e {
        Event::Failed(e) => e.code.clone(),
        e => format!("{e:?}"),
    });
    let want = ["Secure", "ERR_SSL_DECRYPTION_FAILED_OR_BAD_RECORD_MAC"];
    assert_eq!(events.collect::<Vec<String>>(), want);
    assert!(s.e.is_dead());
    assert_eq!(s.e.info().protocol, "TLSv1.3");
    c.take(s.out.filled(), 1 << 20);
    c.take(&broken, 1 << 20);
    assert!(c.e.is_dead());
    assert_eq!(c.e.peer().len(), 1);
}

/// A certificate with one changed byte is never good, and nothing that reads it ends the program.
#[test]
fn certificates_with_a_changed_byte() {
    let now = 1_800_000_000;
    let ca = pki::certs_from_pem(&file("ca.crt")).unwrap();
    let mut store = Store::new();
    store.add(&ca[0]);
    let mut read = 0;
    for name in ["rsa.crt", "ec.crt"] {
        let good = pki::certs_from_pem(&file(name)).unwrap()[0].der().to_vec();
        for i in 0..good.len() {
            for x in [0x01, 0x80, 0xff] {
                let mut der = good.clone();
                der[i] ^= x;
                let Ok(c) = pki::Cert::from_der(&der) else {
                    continue;
                };
                read += 1;
                let (v, chain) = pki::verify(&store, &c, &[], now, Purpose::Server);
                let v = ep9_tls::weigh(v, &chain, 2);
                assert!(v.code != 0 || c.der() == good, "{name} {i} {x}");
                let _ = (
                    c.subject_alt_name(),
                    c.name_parts(false),
                    Spec::default().add_certs(vec![c]),
                );
            }
        }
        for i in 0..good.len() {
            assert!(pki::Cert::from_der(&good[..i]).is_err(), "{name} {i}");
        }
    }
    assert!(read > 1000, "{read}");
}

/// The same for files of keys: an error, or the key as it was. (A file with a password has a sum over its content.)
#[test]
fn keys_with_a_changed_byte() {
    let pfx = file("rsa.pfx");
    let good = pki::pkcs12(&pfx, Some(b"secret")).unwrap().key.unwrap();
    for i in (0..pfx.len()).step_by(11) {
        let mut bad = pfx.clone();
        bad[i] ^= 0x41;
        if let Ok(p) = pki::pkcs12(&bad, Some(b"secret"))
            && let Some(key) = p.key
        {
            assert!(key == good, "{i}");
        }
        assert!(pki::pkcs12(&pfx[..i], Some(b"secret")).is_err(), "{i}");
    }
    let pem = file("ec-locked.key");
    for i in 0..pem.len() {
        let mut bad = pem.clone();
        bad[i] ^= 0x02;
        let _ = pki::private_key_pkcs8(&bad, Some(b"secret"));
        let _ = pki::private_key_pkcs8(&pem[..i], Some(b"secret"));
    }
}

/// A ClientHello of TLS 1.2 with one suite and the extensions of `all`.
fn hello_with(all: &[(u16, &[u8])]) -> Vec<u8> {
    let long = |b: &[u8]| [&(b.len() as u16).to_be_bytes()[..], b].concat();
    let parts = all
        .iter()
        .map(|(n, b)| [&n.to_be_bytes()[..], &long(b)].concat());
    let extensions = long(&parts.collect::<Vec<Vec<u8>>>().concat());
    let start = [3, 3]
        .into_iter()
        .chain([7; 32])
        .chain([0, 0, 2, 0xc0, 0x2f, 1, 0]);
    let body = start.chain(extensions).collect::<Vec<u8>>();
    let message = [&[1, 0][..], &long(&body)].concat();
    let mut wire = vec![0x16, 3, 1];
    wire.extend(long(&message));
    cut(&wire, 1 << 14)
}

/// The name of a server comes from the net: one with a zero byte or with more than 255 bytes never reaches the program.
#[test]
fn names_that_no_client_sends() {
    let name = |n: &[u8]| {
        let one = [&[0][..], &(n.len() as u16).to_be_bytes(), n].concat();
        let list = [&(one.len() as u16).to_be_bytes()[..], &one].concat();
        let mut s = Side::new(TlsEngine::server());
        s.take(&hello_with(&[(0, &list)]), 1 << 20);
        match &s.events[0].1 {
            Event::Hello => s.e.hello().unwrap().server_name.clone(),
            Event::Failed(e) => e.code.clone(),
            e => format!("{e:?}"),
        }
    };
    assert_eq!(name(b"good.example"), "good.example");
    let mut s = Side::new(TlsEngine::server());
    s.take(&hello_with(&[(16, b"\0\x0c\x02h2\x08http/1.1")]), 1 << 20);
    let want = [b"h2".to_vec(), b"http/1.1".to_vec()];
    assert_eq!(s.e.hello().unwrap().protocols, want);
    assert_eq!(name(&[b'a'; 255]).len(), 255);
    for bad in [&b"good.example\0.bad.example"[..], &[b'a'; 256]] {
        assert_eq!(name(bad), "ERR_SSL_DECODE_ERROR");
    }
}

/// What a client said is not kept for as long as the connection lives.
#[test]
fn a_long_hello_does_not_stay() {
    let (client, server) = (Context::new(Spec::default()), Context::new(spec(&["rsa"])));
    let mut run = Run::of(&client, &server);
    run.opts.protocols = (0..5000).map(|i| format!("p{i}").into_bytes()).collect();
    run.answer = |a| a.protocol = Some(Some(b"p7".to_vec()));
    let p = run.go();
    let h = p.server.e.hello().unwrap();
    assert_eq!(h.server_name, "localhost");
    assert!(h.protocols.is_empty() && h.suites.is_empty() && h.schemes.len() > 3);
    assert_eq!(p.server.e.info().alpn.as_deref(), Some(&b"p7"[..]));
}

/// A server that took none of the protocols refuses the client, whatever it sent.
#[test]
fn a_refused_protocol() {
    for offered in [&b"x"[..], b"\0", &[0; 255]] {
        let (client, server) = (Context::new(Spec::default()), Context::new(spec(&["rsa"])));
        let mut run = Run::of(&client, &server);
        run.opts.protocols = vec![offered.to_vec()];
        run.answer = |a| a.protocol = Some(None);
        let p = run.go();
        assert!(!p.server.e.is_open() && p.server.e.info().alpn.is_none());
        let want = "hello,ERR_SSL_NO_APPLICATION_PROTOCOL";
        assert_eq!(p.logs().1, want);
    }
}

#[test]
fn tls13_session_reuse_5x_with_same_token() {
    let client = versions(Spec::default(), 0x0304, 0x0304);
    let server = versions(spec(&["rsa"]), 0x0304, 0x0304);
    let first = Run::of(&client, &server).go();
    assert!(!first.client.e.info().is_reused);
    let token = first.tokens[0];

    for i in 0..5 {
        let mut run = Run::of(&client, &server);
        run.opts.session = Some(&token);
        let p = run.go();
        assert!(p.client.e.info().is_reused, "attempt {i}");
        assert!(p.server.e.info().is_reused, "attempt {i}");
    }

    // Rotating server ticket keys causes a full handshake without polluting `token`.
    let old_keys = server.look(|s| s.ticket_keys.clone());
    server.change(|s| s.ticket_keys = pki::Wiped::from(&[1u8; 48][..]));
    let mut run = Run::of(&client, &server);
    run.opts.session = Some(&token);
    let miss = run.go();
    assert!(!miss.client.e.info().is_reused);

    // Restoring original keys still resumes with `token`.
    server.change(|s| s.ticket_keys = old_keys);
    let mut run = Run::of(&client, &server);
    run.opts.session = Some(&token);
    let hit = run.go();
    assert!(hit.client.e.info().is_reused);
}

#[test]
fn leaf_and_issuer_returns_last_added_cert() {
    let multi = Context::new(spec(&["rsa", "ec"]));
    let (leaf, _) = multi.leaf_and_issuer().unwrap();
    let expected = multi.look(|s| s.leaf().cloned()).unwrap();
    assert_eq!(leaf.der(), expected.der());

    // Also works when only a cert (no private key) has been set.
    let mut cert_only = Spec::default();
    cert_only.add_cert(&file("ec.crt")).unwrap();
    let ctx = Context::new(cert_only);
    let (leaf2, _) = ctx.leaf_and_issuer().unwrap();
    assert_eq!(leaf2.der(), leaf.der());
}

#[test]
fn export_keying_material_rejects_tls13_overflow_before_alloc() {
    let mut s = Spec::default();
    s.suites_13 = ciphers::parse_13("TLS_AES_256_GCM_SHA384").unwrap();
    let client = versions(s, 0x0304, 0x0304);
    let server = versions(spec(&["rsa"]), 0x0304, 0x0304);
    let p = Run::of(&client, &server).go();
    assert_eq!(
        p.client.e.export(b"label", None, 12240).unwrap().len(),
        12240
    );
    assert_eq!(
        p.client.e.export(b"label", None, 12241),
        Err(ExportError::Ssl(TlsError::of("INTERNAL_ERROR")))
    );
    assert_eq!(
        p.client.e.export(b"label", None, 512 * 1024 * 1024),
        Err(ExportError::Ssl(TlsError::of("INTERNAL_ERROR")))
    );
}

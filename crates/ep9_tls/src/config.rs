//! What `tls.createSecureContext` holds, and the configs of rustls that come from it.
//!
//! ```text
//!  Spec ── Context::new ──► Context ─┬─ client config: one for the context
//!                                    └─ server configs: one for each (protocol, client certificates, group, first context)
//! ```
//!
//! | A server whose connection got another context for its name (`addContext`, `SNICallback`) | |
//! |---|---|
//! | from the context that it started with | versions, suites, groups, signature schemes, security level, tickets |
//! | from the one for the name | its certificates and keys, `ca` and `crl`; if it has no certificate: nothing |
//!
//! So a context for a name never makes a server weaker than it was set up (as in node: `SetSniContext`, `SetCACerts`).
//!
//! A config is made at its first use and then shared by all connections: it is a few allocations and a list of
//! signature schemes. A connection with an OCSP answer gets a copy of its own.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use rustls::client::{Resumption, Tls12Resumption};
use rustls::crypto::CryptoProvider;
use rustls::crypto::aws_lc_rs::{default_provider, sign::any_supported_type};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, NoClientAuth, ResolvesServerCert};
use rustls::sign::{CertifiedKey, Signer, SigningKey, SingleCertAndKey};
use rustls::{
    CipherSuite, ClientConfig, DistinguishedName, KeyLog, NamedGroup, ProtocolVersion,
    ServerConfig, SignatureAlgorithm, SignatureScheme, SupportedProtocolVersion,
};

use crate::ciphers::{self, Group};
use crate::export::Secret;
use crate::hello::Hello;
use crate::pki::{self, Cert, Crl, OsslError, Purpose, Store, Wiped};
use crate::session::{ClientSessions, ServerSessions, Tickets};
use crate::{TlsError, current, der, errors, level, verify};

/// The kinds of a key, one place for a certificate each, as in OpenSSL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Rsa,
    Ec,
    Ed25519,
    Other,
}

/// The DER of the OIDs of keys, as they start an algorithm.
fn kind_of(algorithm: &[u8]) -> Kind {
    const RSA: &[u8] = &[6, 9, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1];
    const EC: &[u8] = &[6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1];
    const ED25519: &[u8] = &[6, 3, 0x2b, 0x65, 0x70];
    if algorithm.starts_with(RSA) {
        Kind::Rsa
    } else if algorithm.starts_with(EC) {
        Kind::Ec
    } else if algorithm.starts_with(ED25519) {
        Kind::Ed25519
    } else {
        Kind::Other
    }
}

/// A certificate with its key.
#[derive(Clone)]
pub struct Identity {
    kind: Kind,
    /// The certificate and those that came with it.
    certs: Vec<Cert>,
    key: Option<Arc<dyn SigningKey>>,
}

/// The versions of a context: the numbers of the protocol (0x0303 is TLS 1.2), 0 for no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Versions {
    pub min: u16,
    pub max: u16,
}

const V12: u16 = 0x0303;
const V13: u16 = 0x0304;

impl Versions {
    /// Is a version that we have between the two?
    fn has(self, v: u16) -> bool {
        self.min <= v && (self.max == 0 || v <= self.max)
    }

    /// Is the highest one older than TLS 1.2?
    pub fn is_legacy(self) -> bool {
        self.max != 0 && self.max < V12
    }
}

/// The options of a context. The host fills it in the order of node's JS: `ca`, `cert`, `key`, the rest.
pub struct Spec {
    identities: Vec<Identity>,
    /// A key whose certificate has not come yet.
    loose: Option<(Kind, Wiped)>,
    /// The certificates that the context trusts, and its CRLs.
    cas: Vec<Cert>,
    crls: Vec<Crl>,
    /// A certificate that is no root may end a chain: `allowPartialTrustChain`.
    pub has_partial: bool,
    /// The default certificates of the host count too: there is no `ca`.
    pub wants_roots: bool,
    /// The subjects of `ca`, as the names of a CertificateRequest.
    names: Vec<Vec<u8>>,
    pub versions: Versions,
    pub suites_12: Vec<CipherSuite>,
    pub suites_13: Vec<CipherSuite>,
    groups: Vec<Group>,
    /// The program named the groups.
    has_own_groups: bool,
    schemes: Option<Arc<[SignatureScheme]>>,
    /// `honorCipherOrder`: the order of the server counts.
    pub own_order: bool,
    /// 48 bytes.
    pub ticket_keys: Wiped,
    /// Without `SSL_OP_NO_TICKET`.
    pub has_tickets: bool,
    /// Seconds.
    pub session_timeout: u32,
    pub session_context: Vec<u8>,
    /// OpenSSL's security level, `@SECLEVEL` of `ciphers`.
    pub level: u8,
}

impl Default for Spec {
    fn default() -> Spec {
        let mut ticket_keys = Wiped::new(48);
        // (with no random bytes the keys would be known: then there are no tickets)
        let is_random = aws_lc_rs::rand::fill(&mut ticket_keys).is_ok();
        Spec {
            identities: Vec::new(),
            loose: None,
            cas: Vec::new(),
            crls: Vec::new(),
            has_partial: false,
            wants_roots: false,
            names: Vec::new(),
            versions: Versions::default(),
            suites_12: ciphers::default_12(),
            suites_13: ciphers::default_13(),
            groups: ciphers::GROUPS.to_vec(),
            has_own_groups: false,
            schemes: None,
            own_order: false,
            ticket_keys,
            has_tickets: is_random,
            session_timeout: 300,
            session_context: Vec::new(),
            level: level::DEFAULT,
        }
    }
}

/// An error of the X.509 part of aws-lc that no call of it gives.
fn x509_error(number: u32, reason: &str) -> OsslError {
    OsslError {
        code: format!("ERR_OSSL_X509_{reason}").into(),
        message: format!("error:{number:08x}:X.509 certificate routines:OPENSSL_internal:{reason}"),
        library: "X.509 certificate routines",
        reason: reason.into(),
        function: "OPENSSL_internal",
        stack: Vec::new(),
    }
}

/// An error of TLS among those of certificates.
fn ssl_error(e: &TlsError) -> OsslError {
    OsslError {
        code: e.code.as_str().into(),
        message: e.message(),
        library: errors::LIBRARY,
        reason: e.reason.as_str().into(),
        function: errors::FUNCTION,
        stack: Vec::new(),
    }
}

impl Spec {
    /// `cert`: a chain in PEM, leaf first. A block of it that is broken is an error.
    pub fn add_cert(&mut self, pem: &[u8]) -> Result<(), OsslError> {
        self.add_certs(pki::chain_from_pem(pem)?)
    }

    /// A chain, leaf first. It takes the place of the one with a key of the same kind.
    pub fn add_certs(&mut self, certs: Vec<Cert>) -> Result<(), OsslError> {
        if let Some(i) = certs
            .iter()
            .position(|c| level::is_weak(c.der(), self.level))
        {
            let why = if i == 0 {
                "EE_KEY_TOO_SMALL"
            } else {
                "CA_KEY_TOO_SMALL"
            };
            return Err(ssl_error(&TlsError::of(why)));
        }
        let kind = certs
            .first()
            .and_then(|c| der::cert_parts(c.der()))
            .and_then(|c| der::spki_parts(c.spki))
            .map_or(Kind::Other, |(algorithm, _)| kind_of(algorithm));
        let new = Identity {
            kind,
            certs,
            key: None,
        };
        match self.identities.iter_mut().find(|i| i.kind == kind) {
            Some(old) => *old = new,
            None => self.identities.push(new),
        }
        match self.loose.take() {
            Some((k, pkcs8)) if k == kind => self.add_key(pkcs8),
            loose => {
                self.loose = loose;
                Ok(())
            }
        }
    }

    /// `key`: PKCS#8, out of `pki::private_key_pkcs8`. It must be that of a certificate that is there.
    pub fn add_key(&mut self, pkcs8: Wiped) -> Result<(), OsslError> {
        let kind = pkcs8_kind(&pkcs8);
        let Some(place) = self.identities.iter_mut().find(|i| i.kind == kind) else {
            self.loose = Some((kind, pkcs8));
            return Ok(());
        };
        let der = PrivatePkcs8KeyDer::from(&*pkcs8);
        // (`None`: a key that rustls cannot sign with. A handshake that needs it fails; the context is good)
        let key = any_supported_type(&PrivateKeyDer::Pkcs8(der)).ok();
        let of_cert = place.certs.first().and_then(|c| der::cert_parts(c.der()));
        if let (Some(key), Some(cert)) = (&key, of_cert)
            && let Some(public) = key.public_key()
            && der::spki_parts(&public).map(|p| p.1) != der::spki_parts(cert.spki).map(|p| p.1)
        {
            return Err(x509_error(0x0b00_0074, "KEY_VALUES_MISMATCH"));
        }
        place.key = key;
        Ok(())
    }

    /// The certificates of `ca`: for the check of a chain, and as the names of a CertificateRequest.
    pub fn add_cas(&mut self, certs: Vec<Cert>) {
        let parts = certs.iter().filter_map(|c| der::cert_parts(c.der()));
        self.names.extend(parts.map(|p| p.subject.to_vec()));
        self.cas.extend(certs);
    }

    /// From now on each certificate of a chain is looked up in a CRL.
    pub fn add_crls(&mut self, crls: Vec<Crl>) {
        self.crls.extend(crls);
    }

    /// The store of the context: `roots` are the default certificates of the host.
    fn store(&self, roots: &[Cert]) -> Store {
        let mut store = Store::new();
        for c in roots.iter().chain(&self.cas) {
            store.add(c);
        }
        for c in &self.crls {
            store.add_crl(c);
        }
        if self.has_partial {
            store.allow_partial();
        }
        store
    }

    /// Is there a certificate with a key that can sign?
    pub fn has_identity(&self) -> bool {
        self.identities.iter().any(|i| i.key.is_some())
    }

    /// `ecdhCurve`; `auto` is the default. `false`: a name is not known.
    pub fn set_groups(&mut self, list: &str) -> bool {
        if list == "auto" {
            self.groups = ciphers::GROUPS.to_vec();
            self.has_own_groups = false;
            return true;
        }
        match ciphers::groups(list) {
            Some(groups) => {
                self.groups = groups;
                self.has_own_groups = true;
                true
            }
            None => false,
        }
    }

    /// `sigalgs`. `false`: a name is not known.
    pub fn set_schemes(&mut self, list: &str) -> bool {
        self.schemes = ciphers::schemes(list).map(Into::into);
        self.schemes.is_some()
    }

    /// The group for a client, as OpenSSL 3.5 chooses it: rustls takes the one that it likes best, which is P-384 before
    /// X25519: slow, and for most clients of TLS 1.3 one more round trip. `None`: there is none for both.
    ///
    /// The default list has three parts, the hybrid group, then X25519 and P-256, then P-384. The first part with a
    /// group that the client can use counts, and in it a group that the client sent a key for.
    fn group_for(&self, hello: &Hello, is_13: bool) -> Option<Group> {
        let version = match is_13 {
            true => ProtocolVersion::TLSv1_3,
            false => ProtocolVersion::TLSv1_2,
        };
        let pick = |part: &[Group], offered: &[NamedGroup]| {
            let can = |g: &&Group| g.usable_for_version(version) && offered.contains(&g.name());
            if self.own_order {
                return part.iter().find(can).copied();
            }
            let of_client = |n: &NamedGroup| part.iter().filter(can).find(|g| g.name() == *n);
            offered.iter().find_map(of_client).copied()
        };
        if !is_13 {
            return pick(&self.groups, &hello.groups);
        }
        let parts: Vec<&[Group]> = match self.groups.as_slice() {
            [hybrid, x25519 @ .., p384] if !self.has_own_groups => {
                vec![
                    std::slice::from_ref(hybrid),
                    x25519,
                    std::slice::from_ref(p384),
                ]
            }
            all => vec![all],
        };
        let of = |part: &&[Group]| pick(part, &hello.shares).or_else(|| pick(part, &hello.groups));
        parts.iter().find_map(of)
    }

    /// The certificate that `getCertificate()` shows before the handshake, and its issuer for an OCSP request.
    pub fn leaf(&self) -> Option<&Cert> {
        self.identities.last().and_then(|i| i.certs.first())
    }
}

/// The kind of a key in PKCS#8: `SEQUENCE { version, algorithm, .. }`.
fn pkcs8_kind(mut pkcs8: &[u8]) -> Kind {
    let algorithm = (|| {
        let mut f = der::next(&mut pkcs8)?.body;
        der::next(&mut f)?;
        Some(der::next(&mut f)?.body)
    })();
    algorithm.map_or(Kind::Other, kind_of)
}

/// Which client certificates a server asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Auth {
    #[default]
    None,
    /// `requestCert`.
    Asked,
    /// `requestCert` and `rejectUnauthorized`.
    Needed,
}

/// What makes one server config differ from another of the same context.
struct ServerKey {
    protocol: Option<Vec<u8>>,
    auth: Auth,
    group: Option<NamedGroup>,
    /// The provider of the context that the connection started with: each change of that context gives it a new one.
    first: Arc<CryptoProvider>,
}

impl PartialEq for ServerKey {
    fn eq(&self, other: &ServerKey) -> bool {
        self.protocol == other.protocol
            && self.auth == other.auth
            && self.group == other.group
            && Arc::ptr_eq(&self.first, &other.first)
    }
}

/// A context: fixed options and the configs that were made from them.
pub struct Context {
    spec: RefCell<Spec>,
    client: RefCell<Option<Arc<ClientConfig>>>,
    servers: RefCell<Vec<(ServerKey, Arc<ServerConfig>)>>,
    tickets: RefCell<Option<Arc<Tickets>>>,
    certified: RefCell<Option<Vec<Arc<CertifiedKey>>>>,
    provider: RefCell<Option<Arc<CryptoProvider>>>,
    /// The store with the default certificates, and the one of `ca` alone.
    full: RefCell<Option<Arc<Store>>>,
    own: RefCell<Option<Arc<Store>>>,
}

/// The most server configs that a context keeps: a program has a few protocols.
const SERVERS: usize = 16;

impl Context {
    pub fn new(spec: Spec) -> Rc<Context> {
        Rc::new(Context {
            spec: RefCell::new(spec),
            client: RefCell::default(),
            servers: RefCell::default(),
            tickets: RefCell::default(),
            certified: RefCell::default(),
            provider: RefCell::default(),
            full: RefCell::default(),
            own: RefCell::default(),
        })
    }

    /// The context that gives the certificates and the trust of a connection: `chosen`, the one for the name of the
    /// client, if it has a certificate; else `first`, with which the connection started.
    pub fn of_name<'a>(first: &'a Rc<Context>, chosen: Option<&'a Rc<Context>>) -> &'a Rc<Context> {
        chosen.filter(|c| c.has_identity()).unwrap_or(first)
    }

    /// Looks at the options.
    pub fn look<R>(&self, f: impl FnOnce(&Spec) -> R) -> R {
        f(&self.spec.borrow())
    }

    /// Changes the options: connections that start later see it.
    pub fn change<R>(&self, f: impl FnOnce(&mut Spec) -> R) -> R {
        self.client.take();
        self.servers.take();
        self.tickets.take();
        self.certified.take();
        self.provider.take();
        self.full.take();
        self.own.take();
        f(&mut self.spec.borrow_mut())
    }

    /// The store for the check of the peer. `roots` gives the one with the default certificates.
    pub fn trust(&self, roots: impl FnOnce() -> Arc<Store>) -> Arc<Store> {
        let mut made = self.full.borrow_mut();
        let made = made.get_or_insert_with(|| {
            let spec = self.spec.borrow();
            let is_bare = spec.cas.is_empty() && spec.crls.is_empty() && !spec.has_partial;
            match (spec.wants_roots, is_bare) {
                (true, true) => roots(),
                (true, false) => Arc::new(spec.store(roots().certs())),
                (false, _) => Arc::new(spec.store(&[])),
            }
        });
        Arc::clone(made)
    }

    /// The store of `ca` alone: it completes the chain of a certificate of ours.
    fn own_store(&self) -> Arc<Store> {
        let mut made = self.own.borrow_mut();
        let made = made.get_or_insert_with(|| Arc::new(self.spec.borrow().store(&[])));
        Arc::clone(made)
    }

    /// The signature schemes of a client that the context has too, in the order of the context (`getSharedSigalgs`).
    pub fn shared_schemes(&self, offered: &[SignatureScheme]) -> Vec<SignatureScheme> {
        let own = self.schemes();
        let own = own.as_deref().unwrap_or(&ciphers::DEFAULT_SCHEMES);
        let both = own.iter().copied().filter(|s| offered.contains(s));
        both.collect::<Vec<SignatureScheme>>()
    }

    pub(crate) fn schemes(&self) -> Option<Arc<[SignatureScheme]>> {
        self.spec.borrow().schemes.clone()
    }

    fn provider(&self) -> Arc<CryptoProvider> {
        let mut made = self.provider.borrow_mut();
        let made = made.get_or_insert_with(|| {
            let spec = self.spec.borrow();
            let of = |v: u16, suites: &[CipherSuite]| {
                let suites = if spec.versions.has(v) { suites } else { &[] };
                suites.to_vec()
            };
            let suites = [of(V13, &spec.suites_13), of(V12, &spec.suites_12)].concat();
            Arc::new(CryptoProvider {
                cipher_suites: suites
                    .iter()
                    .filter_map(|id| ciphers::supported(*id))
                    .collect::<Vec<rustls::SupportedCipherSuite>>(),
                kx_groups: spec.groups.clone(),
                ..default_provider()
            })
        });
        Arc::clone(made)
    }

    /// Is there a version with a suite?
    pub(crate) fn has_suites(&self) -> bool {
        !self.versions().is_empty()
    }

    /// Does it speak TLS 1.3?
    pub(crate) fn has_13(&self) -> bool {
        self.versions().iter().any(|v| v.version == V13.into())
    }

    fn versions(&self) -> Vec<&'static SupportedProtocolVersion> {
        let spec = self.spec.borrow();
        let all = [
            (V13, &rustls::version::TLS13, &spec.suites_13),
            (V12, &rustls::version::TLS12, &spec.suites_12),
        ];
        all.iter()
            .filter(|(n, _, suites)| spec.versions.has(*n) && !suites.is_empty())
            .map(|(_, v, _)| *v)
            .collect::<Vec<&'static SupportedProtocolVersion>>()
    }

    /// Is there a certificate with a key?
    pub(crate) fn has_identity(&self) -> bool {
        self.spec.borrow().has_identity()
    }

    /// The certificates with their chains and keys. A chain of one certificate is completed out of the store, as
    /// OpenSSL does it (without `SSL_MODE_NO_AUTO_CHAIN`).
    pub(crate) fn certified(&self) -> Vec<Arc<CertifiedKey>> {
        let mut made = self.certified.borrow_mut();
        let made = made.get_or_insert_with(|| {
            let store = self.own_store();
            let spec = self.spec.borrow();
            let with_key = spec.identities.iter().filter_map(|i| {
                let key = i.key.clone()?;
                let chain = full_chain(&store, &i.certs);
                let chain = chain.iter().map(|c| CertificateDer::from(c.der().to_vec()));
                Some(Arc::new(CertifiedKey::new(
                    chain.collect::<Vec<CertificateDer<'static>>>(),
                    key,
                )))
            });
            with_key.collect::<Vec<Arc<CertifiedKey>>>()
        });
        made.clone()
    }

    /// The certificate and its issuer, for `getCertificate()` / `getIssuer()` and the event 'OCSPRequest'.
    pub fn leaf_and_issuer(&self) -> Option<(Cert, Option<Cert>)> {
        let spec = self.spec.borrow();
        let i = spec
            .identities
            .iter()
            .rev()
            .find(|i| i.key.is_some())
            .or_else(|| spec.identities.last())?;
        let chain = full_chain(&self.own_store(), &i.certs);
        Some((chain.first()?.clone(), chain.get(1).cloned()))
    }

    /// The tickets of the context, by its keys.
    pub(crate) fn tickets(&self) -> Option<Arc<Tickets>> {
        let mut made = self.tickets.borrow_mut();
        if made.is_none() {
            let s = self.spec.borrow();
            let timeout = s.session_timeout;
            *made = Tickets::new(&s.ticket_keys, &s.session_context, timeout, s.has_tickets);
        }
        made.clone()
    }

    /// The config of a client of this context.
    pub(crate) fn client(&self) -> Result<Arc<ClientConfig>, TlsError> {
        if let Some(made) = &*self.client.borrow() {
            return Ok(Arc::clone(made));
        }
        let mut config = ClientConfig::builder_with_provider(self.provider())
            .with_protocol_versions(&self.versions())
            .map_err(|_| no_version())?
            .dangerous()
            .with_custom_certificate_verifier(verify::of_server())
            .with_client_cert_resolver(verify::own_certs());
        config.resumption = Resumption::store(Arc::new(ClientSessions))
            .tls12_resumption(Tls12Resumption::SessionIdOrTickets);
        config.key_log = key_log();
        // (node has no compression of certificates unless the program asks for it)
        config.cert_decompressors = Vec::new();
        config.cert_compressors = Vec::new();
        let made = Arc::new(config);
        *self.client.borrow_mut() = Some(Arc::clone(&made));
        Ok(made)
    }

    /// The config of a server connection: `protocol` is the one of ALPN that was chosen, `first` the context that the
    /// connection started with. `self` gives the certificates and the names of its authorities, `first` all else.
    pub(crate) fn server(
        &self,
        first: &Context,
        hello: &Hello,
        protocol: Option<&[u8]>,
        auth: Auth,
        ocsp: Option<Vec<u8>>,
    ) -> Result<Arc<ServerConfig>, TlsError> {
        let mut provider = first.provider();
        let versions = first.versions();
        let is_13 = hello.version >= V13 && versions.iter().any(|v| v.version == V13.into());
        let group = first.spec.borrow().group_for(hello, is_13);
        let key = ServerKey {
            protocol: protocol.map(<[u8]>::to_vec),
            auth,
            group: group.map(|g| g.name()),
            first: Arc::clone(&provider),
        };
        if ocsp.is_none()
            && let Some((_, made)) = self.servers.borrow().iter().find(|(k, _)| *k == key)
        {
            return Ok(Arc::clone(made));
        }
        if let Some(group) = group {
            provider = Arc::new(CryptoProvider {
                kx_groups: vec![group],
                ..(*provider).clone()
            });
        }
        let builder = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&versions)
            .map_err(|_| no_version())?;
        let builder = if auth == Auth::None {
            builder.with_client_cert_verifier(Arc::new(NoClientAuth))
        } else {
            let names = self.spec.borrow();
            let names = names
                .names
                .iter()
                .map(|n| DistinguishedName::from(n.clone()));
            builder.with_client_cert_verifier(Arc::new(verify::OfClient {
                is_needed: auth == Auth::Needed,
                names: names.collect::<Arc<[DistinguishedName]>>(),
            }))
        };
        let is_single = ocsp.is_some();
        let mut config = builder.with_cert_resolver(Arc::new(Chooser::new(self, first, ocsp)));
        config.ignore_client_order = first.spec.borrow().own_order;
        config.alpn_protocols = protocol
            .map(<[u8]>::to_vec)
            .into_iter()
            .collect::<Vec<Vec<u8>>>();
        config.session_storage = Arc::new(ServerSessions);
        if let Some(t) = first.tickets() {
            config.ticketer = t;
        }
        config.key_log = key_log();
        config.cert_decompressors = Vec::new();
        config.cert_compressors = Vec::new();
        let made = Arc::new(config);
        if !is_single {
            let mut servers = self.servers.borrow_mut();
            if servers.len() >= SERVERS {
                servers.remove(0);
            }
            servers.push((key, Arc::clone(&made)));
        }
        Ok(made)
    }
}

fn no_version() -> TlsError {
    TlsError::of("NO_SUPPORTED_VERSIONS_ENABLED")
}

/// The chain to send: what came with the certificate, or for one alone its path in the store.
fn full_chain(store: &Store, certs: &[Cert]) -> Vec<Cert> {
    let [leaf] = certs else {
        return certs.to_vec();
    };
    let (_, chain) = pki::verify(store, leaf, &[], now(), Purpose::Server);
    if chain.is_empty() {
        certs.to_vec()
    } else {
        chain
    }
}

/// The seconds since 1970.
pub(crate) fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// `keys`, which sign with `schemes` only.
pub(crate) fn limited(
    mut keys: Vec<Arc<CertifiedKey>>,
    schemes: Option<&Arc<[SignatureScheme]>>,
) -> Vec<Arc<CertifiedKey>> {
    if let Some(schemes) = schemes {
        for k in &mut keys {
            let key = Arc::new(Limited {
                key: Arc::clone(&k.key),
                schemes: Arc::clone(schemes),
            });
            *k = Arc::new(CertifiedKey::new(k.cert.clone(), key));
        }
    }
    keys
}

/// A key that signs with the schemes of `sigalgs` only.
#[derive(Debug)]
struct Limited {
    key: Arc<dyn SigningKey>,
    schemes: Arc<[SignatureScheme]>,
}

impl SigningKey for Limited {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        // (the order of the server counts, as in OpenSSL)
        let both = self.schemes.iter().copied().filter(|s| offered.contains(s));
        both.into_iter().find_map(|s| self.key.choose_scheme(&[s]))
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        self.key.algorithm()
    }
}

/// The certificate of a server for a ClientHello.
#[derive(Debug)]
struct Chooser {
    keys: Vec<Arc<CertifiedKey>>,
    one: Option<SingleCertAndKey>,
    suites_12: Vec<CipherSuite>,
    has_13: bool,
}

impl Chooser {
    fn new(context: &Context, first: &Context, ocsp: Option<Vec<u8>>) -> Chooser {
        let mut keys = limited(context.certified(), first.schemes().as_ref());
        if let Some(ocsp) = ocsp {
            for k in &mut keys {
                *k = Arc::new(CertifiedKey {
                    cert: k.cert.clone(),
                    key: Arc::clone(&k.key),
                    ocsp: Some(ocsp.clone()),
                });
            }
        }
        let spec = first.spec.borrow();
        Chooser {
            one: match keys.as_slice() {
                [one] => Some(Arc::clone(one).into()),
                _ => None,
            },
            keys,
            suites_12: spec.suites_12.clone(),
            has_13: spec.versions.has(V13) && !spec.suites_13.is_empty(),
        }
    }
}

impl ResolvesServerCert for Chooser {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        if let Some(one) = &self.one {
            return one.resolve(hello);
        }
        let offered = hello.cipher_suites();
        let can_sign =
            |k: &&Arc<CertifiedKey>| k.key.choose_scheme(hello.signature_schemes()).is_some();
        if self.has_13 && !current::with(|n| n.is_old) {
            return self.keys.iter().find(can_sign).cloned();
        }
        // TLS 1.2: the suite names the kind of the certificate.
        let common = self.suites_12.iter().filter(|s| offered.contains(s));
        for id in common {
            let is_rsa = ciphers::by_id(*id).is_some_and(|s| s.name.contains("-RSA-"));
            let fits = |k: &&Arc<CertifiedKey>| {
                (k.key.algorithm() == SignatureAlgorithm::RSA) == is_rsa && can_sign(k)
            };
            if let Some(k) = self.keys.iter().find(fits) {
                return Some(Arc::clone(k));
            }
        }
        self.keys.first().cloned()
    }
}

/// The event 'keylog': lines for the connection that runs now; and the secret for `exportKeyingMaterial`.
#[derive(Debug)]
struct Lines;

fn key_log() -> Arc<dyn KeyLog> {
    static ONE: LazyLock<Arc<Lines>> = LazyLock::new(|| Arc::new(Lines));
    ONE.clone()
}

impl KeyLog for Lines {
    fn log(&self, label: &str, client_random: &[u8], secret: &[u8]) {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        current::with(|n| {
            if let Some(secret) = Secret::of(label, client_random, secret) {
                n.secret = Some(secret);
            }
            // (rustls has this secret for each ticket; node shows it with early data only, which nobody here uses)
            if let Some(list) = &mut n.keylog
                && label != "CLIENT_EARLY_TRAFFIC_SECRET"
            {
                let line = format!("{label} {} {}\n", hex(client_random), hex(secret));
                list.push(line.into_bytes());
            }
        });
    }

    fn will_log(&self, _label: &str) -> bool {
        true
    }
}

/// `TLSv1.2` for the number of a version.
pub(crate) fn version_name(v: ProtocolVersion) -> &'static str {
    match v {
        ProtocolVersion::TLSv1_3 => "TLSv1.3",
        ProtocolVersion::TLSv1_2 => "TLSv1.2",
        _ => "",
    }
}

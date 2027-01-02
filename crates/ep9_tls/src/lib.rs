//! TLS for `node:tls` and `node:https`: no JS, no socket. Bytes go in, bytes come out, and events.
//!
//! ```text
//!   Spec (key, cert, ca, ciphers, versions, ..) ─► Context ─► the configs of rustls, made once for each form
//!                                                     │
//!   bytes of the peer ─► TlsEngine::feed ─► hello.rs: the ClientHello, held until the host chose a context
//!                                    ─► rustls (unbuffered): records ─► plain bytes + Event
//!   plain bytes ─► TlsEngine::seal ─► records
//! ```
//!
//! | File | What |
//! |---|---|
//! | `engine.rs` | one connection: [`TlsEngine`], [`Event`], [`Info`] |
//! | `config.rs` | [`Context`]: what `tls.createSecureContext` holds, and the configs of rustls that it gives |
//! | `hello.rs` | the reader of a ClientHello: name, protocols, session, groups, signature schemes |
//! | `ciphers.rs` | the cipher strings of OpenSSL, the names of suites, groups and schemes |
//! | `session.rs` | the sessions of clients by a token, the tickets of a server |
//! | `level.rs` | the security level of OpenSSL: no weak key and no weak hash in a chain |
//! | `verify.rs` | the verifiers that we give to rustls: they check signatures and leave the chain to the host |
//! | `errors.rs` | [`TlsError`]: an error of rustls with the code of OpenSSL |
//! | `export.rs` | `exportKeyingMaterial`, out of the key log |
//! | `roots.rs`, `system.rs` | node's own list of root certificates; those of the system |
//! | `current.rs` | what rustls tells in its callbacks, for the connection that runs now |
//! | `der.rs` | the few fields of a certificate that TLS itself needs |
//!
//! Certificates, their chains and private keys are those of `ep9_crypto::pki`.
#![forbid(unsafe_code)]

pub mod ciphers;
mod config;
mod current;
mod der;
mod engine;
mod errors;
mod export;
mod hello;
mod level;
mod roots;
mod session;
mod system;
mod verify;

pub use config::{Context, Identity, Spec, Versions};
pub use engine::{Answer, ClientOpts, Event, Info, Sealed, Sink, TlsEngine};
/// Certificates and keys.
pub use ep9_crypto::pki;
pub use errors::{FUNCTION, LIBRARY, TlsError};
pub use export::ExportError;
pub use hello::Hello;
pub use level::weigh;
pub use roots::{bundled, to_pem};
pub use session::{Token, context_id};
pub use system::{from_files as openssl_certs, native as system_certs};

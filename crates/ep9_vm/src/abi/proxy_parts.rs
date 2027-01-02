//! The target and the handler of a proxy, for a host that shows values: it asks the proxy nothing
//! (V8's `Proxy::GetTarget` and `Proxy::GetHandler`).

use super::{Cx, Local};
use crate::proxy;

impl<'s> Cx<'s> {
    /// `([[ProxyTarget]], [[ProxyHandler]])` of the proxy `v`; both are null once it is revoked.
    /// `None` for any other value. Runs no JS, never throws, never allocates.
    pub fn proxy_parts(&self, v: impl Into<Local<'s>>) -> Option<(Local<'s>, Local<'s>)> {
        let p = v.into().bits();
        if !proxy::is_proxy(p) || crate::guard::is_guarded(p) {
            return None;
        }
        let handler: Local<'s> = Self::local(proxy::handler(p));
        // (the target of a revoked class proxy is undefined)
        Some(match handler.is_null() {
            true => (Local::null(), Local::null()),
            false => (Self::local(proxy::target(p)), handler),
        })
    }
}

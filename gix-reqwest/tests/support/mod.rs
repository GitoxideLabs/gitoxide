#![allow(dead_code)]

pub mod delay_layer;
pub mod delay_server;
pub mod error;
pub mod not_tcp;
pub mod server;

#[cfg(not(target_arch = "wasm32"))]
pub struct PendingResolver;

#[cfg(not(target_arch = "wasm32"))]
impl gix_reqwest::dns::Resolve for PendingResolver {
    fn resolve(&self, _name: gix_reqwest::dns::Name) -> gix_reqwest::dns::Resolving {
        Box::pin(std::future::pending())
    }
}

// TODO: remove once done converting to new support server?
#[allow(unused)]
pub static DEFAULT_USER_AGENT: &str =
    concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

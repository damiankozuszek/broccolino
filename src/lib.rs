//! Silnik synchronizacji plików. Opis architektury: README.md.
pub mod accounts;
pub mod broccoli;
pub mod chunk;
pub mod client;
pub mod face;
pub mod meta;
pub mod net;
pub mod proto;
pub mod server;
pub mod state;
pub mod store;
pub mod util;

/// Wersja programu, a przy budowaniu wydania jego znacznik.
pub const VERSION: &str = match option_env!("BROC_BUILD") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};

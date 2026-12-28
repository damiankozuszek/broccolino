//! The file synchronization engine. The architecture is described in README.md.
pub mod accounts;
pub mod broccoli;
pub mod chunk;
pub mod client;
pub mod face;
#[cfg(feature = "desktop")]
pub mod gui;
pub mod i18n;
pub mod look;
pub mod meta;
pub mod net;
pub mod palette;
pub mod proto;
pub mod server;
pub mod state;
pub mod store;
pub mod util;

/// The program version, or the release tag when a release is being built.
pub const VERSION: &str = match option_env!("BROC_BUILD") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};

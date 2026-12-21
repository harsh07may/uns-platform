//! Who is calling, and what they may do.
//!
//! People sign in with an email and a password and carry a session cookie;
//! integrations carry an API token; `CONTROL_API_TOKEN` survives as the
//! bootstrap credential for scripts and break-glass. Each resolves to a
//! `Principal`, and each handler names the one `Permission` it needs.

pub mod role;
pub mod secret;
pub mod store;
pub mod throttle;

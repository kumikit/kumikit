//! The client plugin store (ADR 0013; `docs/spec/07-ui-plugins.md#manifest`). It lives in
//! `kumikit_registry::client_store`, shared with `kumikit plugin add`, which installs UI
//! plugins into the same directory.

pub use kumikit_registry::client_store::*;

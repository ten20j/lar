//! The LG ThinQ Connect mock: devices, state and control. Stub: card L fills this in.

use std::sync::{Arc, Mutex};

use axum::Router;

#[derive(Default)]
struct Inner {}

/// Test hooks for the ThinQ mock.
#[derive(Clone, Default)]
pub struct Handle(#[allow(dead_code)] Arc<Mutex<Inner>>);

/// The mock's routes, served under `/thinq`.
pub fn router(_h: Handle) -> Router {
    Router::new()
}

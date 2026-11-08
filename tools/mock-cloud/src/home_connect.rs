//! The Home Connect mock: OAuth device flow, appliances and the event stream. Stub: card HA fills this in.

use std::sync::{Arc, Mutex};

use axum::Router;

#[derive(Default)]
struct Inner {}

/// Test hooks for the Home Connect mock.
#[derive(Clone, Default)]
pub struct Handle(#[allow(dead_code)] Arc<Mutex<Inner>>);

/// The mock's routes, served under `/home_connect`.
pub fn router(_h: Handle) -> Router {
    Router::new()
}

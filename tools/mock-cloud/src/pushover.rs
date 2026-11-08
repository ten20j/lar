//! The Pushover mock: `POST /1/messages.json`. Stub: card P fills this in.

use std::sync::{Arc, Mutex};

use axum::Router;

#[derive(Default)]
struct Inner {}

/// Test hooks for the Pushover mock.
#[derive(Clone, Default)]
pub struct Handle(#[allow(dead_code)] Arc<Mutex<Inner>>);

/// The mock's routes, served under `/pushover`.
pub fn router(_h: Handle) -> Router {
    Router::new()
}

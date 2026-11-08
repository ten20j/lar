//! What core gives a plugin: publish, health, an HTTP client and cancellation.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::types::{Attributes, EntityId, Health, PublishError};

/// What core gives a plugin. Cheap to clone.
#[derive(Clone)]
pub struct Ctx {
    domain: &'static str,
    backend: Arc<dyn CtxBackend>,
    http: reqwest::Client,
    cancel: CancellationToken,
}

impl Ctx {
    /// Builds a context; core does this once per plugin, tests use `testing::fake_ctx`.
    pub fn new(
        domain: &'static str,
        backend: Arc<dyn CtxBackend>,
        http: reqwest::Client,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            domain,
            backend,
            http,
            cancel,
        }
    }

    /// The plugin's domain, for example `ntfy`.
    pub fn domain(&self) -> &'static str {
        self.domain
    }

    /// Sets an entity's state; fails if the plugin doesn't own the entity.
    pub fn publish(
        &self,
        entity: &EntityId,
        state: impl Into<String>,
        attributes: Attributes,
    ) -> Result<(), PublishError> {
        self.backend
            .publish(self.domain, entity, state.into(), attributes)
    }

    /// Reports the plugin's health.
    pub fn set_health(&self, health: Health) {
        self.backend.set_health(self.domain, health);
    }

    /// The shared HTTP client.
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// The current wall-clock time, from core's clock.
    pub fn now(&self) -> jiff::Timestamp {
        self.backend.now()
    }

    /// Completes when the plugin should stop.
    pub async fn cancelled(&self) {
        self.cancel.cancelled().await;
    }

    /// True once the plugin should stop.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// Implemented by lar-core (A2) and by `testing::FakeBackend`.
pub trait CtxBackend: Send + Sync + 'static {
    /// Sets an entity's state on behalf of `domain`.
    fn publish(
        &self,
        domain: &'static str,
        entity: &EntityId,
        state: String,
        attributes: Attributes,
    ) -> Result<(), PublishError>;
    /// Records `domain`'s health.
    fn set_health(&self, domain: &'static str, health: Health);
    /// The current wall-clock time.
    fn now(&self) -> jiff::Timestamp;
}

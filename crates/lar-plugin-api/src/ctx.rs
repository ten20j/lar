//! What core gives a plugin: publish, health, an HTTP client and cancellation.

use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_util::sync::CancellationToken;

use crate::types::{
    Attributes, BoxFuture, EntityDesc, EntityId, Event, Health, PluginError, PublishError, State,
};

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

    /// Declares entities at runtime, for appliances discovered over the network (D2).
    pub fn add_entities(&self, entities: &[EntityDesc]) -> Result<(), PublishError> {
        self.backend.add_entities(self.domain, entities)
    }

    /// Reads a key from this plugin's own namespace; keys don't collide with other plugins'.
    pub async fn kv_get(&self, key: &str) -> Result<Option<Vec<u8>>, PluginError> {
        self.backend.kv_get(self.domain, key).await
    }

    /// Queued; durable within a moment.
    pub fn kv_put(&self, key: &str, value: Vec<u8>) {
        self.backend.kv_put(self.domain, key, value);
    }

    /// Like [`Ctx::kv_get`], decoding the value as JSON.
    pub async fn kv_get_json<T: DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<T>, PluginError> {
        match self.kv_get(key).await? {
            None => Ok(None),
            Some(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| PluginError::Other(anyhow::anyhow!("kv key {key}: {e}"))),
        }
    }

    /// Like [`Ctx::kv_put`], encoding the value as JSON. A value that can't be encoded is dropped.
    pub fn kv_put_json<T: Serialize>(&self, key: &str, value: &T) {
        match serde_json::to_vec(value) {
            Ok(bytes) => self.kv_put(key, bytes),
            Err(e) => eprintln!("lar: kv_put_json {key}: {e}"),
        }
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

    /// The current state of any entity, whoever owns it (D96).
    pub fn state(&self, entity_id: &str) -> Option<Arc<State>> {
        self.backend.state(entity_id)
    }

    /// Every later event on the bus. On `RecvError::Lagged`, re-read what you need with
    /// [`Ctx::state`].
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.backend.subscribe()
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
    /// Declares more entities for `domain` while it runs.
    fn add_entities(
        &self,
        domain: &'static str,
        entities: &[EntityDesc],
    ) -> Result<(), PublishError>;
    /// Reads `key` in `domain`'s kv namespace.
    fn kv_get(
        &self,
        domain: &'static str,
        key: &str,
    ) -> BoxFuture<'static, Result<Option<Vec<u8>>, PluginError>>;
    /// Queues a write of `key` in `domain`'s kv namespace.
    fn kv_put(&self, domain: &'static str, key: &str, value: Vec<u8>);
    /// The current state of any entity. Default: none, for backends that can't read states.
    fn state(&self, _entity_id: &str) -> Option<Arc<State>> {
        None
    }
    /// A receiver for the event bus. Default: one whose sender is already gone, so its first
    /// `recv` is `Closed`.
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event> {
        tokio::sync::broadcast::channel(1).1
    }
}

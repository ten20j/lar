//! Test helpers for plugin authors (feature `testing`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio_util::sync::CancellationToken;

use crate::ctx::{Ctx, CtxBackend};
use crate::types::{
    Attributes, BoxFuture, EntityDesc, EntityId, Event, Health, PluginError, PublishError, State,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panicking test thread must not hide what was recorded.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Accepts every publish and records it, plus every health change.
pub struct FakeBackend {
    /// Every `(entity, state, attributes)` published, in order.
    pub published: Mutex<Vec<(EntityId, String, Attributes)>>,
    /// Every health value set, in order.
    pub health: Mutex<Vec<Health>>,
    /// Every `add_entities` call's entities, in order.
    pub added: Mutex<Vec<EntityDesc>>,
    /// Keys as the plugin wrote them, without a namespace.
    pub kv: Mutex<BTreeMap<String, Vec<u8>>>,
    /// The current state of every entity set with `set_state` or `publish`.
    pub states: Mutex<BTreeMap<String, Arc<State>>>,
    events: tokio::sync::broadcast::Sender<Event>,
    now: Mutex<jiff::Timestamp>,
}

impl FakeBackend {
    /// A backend whose clock starts at 2026-01-01T00:00:00Z.
    pub fn new() -> Self {
        Self {
            published: Mutex::new(Vec::new()),
            health: Mutex::new(Vec::new()),
            added: Mutex::new(Vec::new()),
            kv: Mutex::new(BTreeMap::new()),
            states: Mutex::new(BTreeMap::new()),
            events: tokio::sync::broadcast::channel(1024).0,
            now: Mutex::new(jiff::Timestamp::from_second(1_767_225_600).unwrap_or_default()),
        }
    }

    /// Sets what `Ctx::now` returns.
    pub fn set_now(&self, now: jiff::Timestamp) {
        *lock(&self.now) = now;
    }

    /// Stores `entity`'s state, as another plugin's publish would, and sends `StateChanged`.
    /// Like core, it does nothing when neither the state nor the attributes change.
    pub fn set_state(&self, entity: &EntityId, state: impl Into<String>, attributes: Attributes) {
        let state = state.into();
        let now = self.now();
        let event = {
            let mut states = lock(&self.states);
            let old = states.get(entity.as_str()).cloned();
            if old
                .as_ref()
                .is_some_and(|o| o.state == state && o.attributes == attributes)
            {
                return;
            }
            let last_changed = match &old {
                Some(o) if o.state == state => o.last_changed,
                _ => now,
            };
            let new = Arc::new(State {
                entity_id: entity.clone(),
                state,
                attributes,
                last_changed,
                last_updated: now,
            });
            states.insert(entity.to_string(), new.clone());
            Event::StateChanged {
                entity_id: entity.clone(),
                old,
                new,
            }
        };
        // No receivers is fine: the send fails only when nobody listens.
        let _ = self.events.send(event);
    }
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CtxBackend for FakeBackend {
    fn publish(
        &self,
        _domain: &'static str,
        entity: &EntityId,
        state: String,
        attributes: Attributes,
    ) -> Result<(), PublishError> {
        lock(&self.published).push((entity.clone(), state.clone(), attributes.clone()));
        self.set_state(entity, state, attributes);
        Ok(())
    }

    fn state(&self, entity_id: &str) -> Option<Arc<State>> {
        lock(&self.states).get(entity_id).cloned()
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    fn set_health(&self, _domain: &'static str, health: Health) {
        lock(&self.health).push(health);
    }

    fn now(&self) -> jiff::Timestamp {
        *lock(&self.now)
    }

    fn add_entities(
        &self,
        _domain: &'static str,
        entities: &[EntityDesc],
    ) -> Result<(), PublishError> {
        lock(&self.added).extend_from_slice(entities);
        Ok(())
    }

    fn kv_get(
        &self,
        _domain: &'static str,
        key: &str,
    ) -> BoxFuture<'static, Result<Option<Vec<u8>>, PluginError>> {
        let value = lock(&self.kv).get(key).cloned();
        Box::pin(async move { Ok(value) })
    }

    fn kv_put(&self, _domain: &'static str, key: &str, value: Vec<u8>) {
        lock(&self.kv).insert(key.to_string(), value);
    }
}

/// A context wired to a [`FakeBackend`], plus the token that cancels it.
pub fn fake_ctx(domain: &'static str) -> (Ctx, Arc<FakeBackend>, CancellationToken) {
    let backend = Arc::new(FakeBackend::new());
    let cancel = CancellationToken::new();
    let ctx = Ctx::new(domain, backend.clone(), test_http_client(), cancel.clone());
    (ctx, backend, cancel)
}

/// Installs ring as the process-wide rustls provider (idempotent) and returns a plain client.
///
/// reqwest's `rustls-no-provider` feature builds its TLS config from rustls's process-wide
/// default provider, so installing ring first is all `Client` needs.
pub fn test_http_client() -> reqwest::Client {
    // Err means a provider is already installed, which is exactly what we want.
    let _ = rustls::crypto::ring::default_provider().install_default();
    // Building only fails if TLS setup is broken, and a test should stop loudly then.
    reqwest::Client::builder()
        .build()
        .expect("test HTTP client should build")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_ctx_records_a_publish() {
        let (ctx, backend, _cancel) = fake_ctx("demo");
        let id = EntityId::new("sensor.demo").unwrap();
        let mut attrs = Attributes::new();
        attrs.insert("k".into(), serde_json::json!(1));
        ctx.publish(&id, "on", attrs.clone()).unwrap();
        ctx.set_health(Health::Ok);

        assert_eq!(ctx.domain(), "demo");
        assert_eq!(
            *backend.published.lock().unwrap(),
            vec![(id, "on".to_string(), attrs)]
        );
        assert_eq!(*backend.health.lock().unwrap(), vec![Health::Ok]);
    }

    #[tokio::test]
    async fn fake_backend_records_added_entities_and_kv() {
        let (ctx, backend, _cancel) = fake_ctx("demo");
        let desc = EntityDesc {
            id: EntityId::new("sensor.a").unwrap(),
            name: None,
        };
        ctx.add_entities(std::slice::from_ref(&desc)).unwrap();
        assert_eq!(*backend.added.lock().unwrap(), vec![desc]);

        assert_eq!(ctx.kv_get("k").await.unwrap(), None);
        ctx.kv_put("k", b"v".to_vec());
        ctx.kv_put_json("j", &vec![1, 2]);
        assert_eq!(ctx.kv_get("k").await.unwrap(), Some(b"v".to_vec()));
        assert_eq!(
            ctx.kv_get_json::<Vec<i32>>("j").await.unwrap(),
            Some(vec![1, 2])
        );
        assert_eq!(
            backend.kv.lock().unwrap().keys().collect::<Vec<_>>(),
            vec!["j", "k"]
        );
    }

    #[test]
    fn fake_ctx_now_is_settable() {
        let (ctx, backend, _cancel) = fake_ctx("demo");
        let t: jiff::Timestamp = "2026-06-01T12:00:00Z".parse().unwrap();
        backend.set_now(t);
        assert_eq!(ctx.now(), t);
    }

    #[tokio::test]
    async fn fake_ctx_cancellation() {
        let (ctx, _backend, cancel) = fake_ctx("demo");
        assert!(!ctx.is_cancelled());
        cancel.cancel();
        ctx.cancelled().await;
        assert!(ctx.is_cancelled());
    }

    #[tokio::test]
    async fn test_http_client_builds() {
        let _a = test_http_client();
        // A second call must also work: installing the provider is idempotent.
        let _b = test_http_client();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    #[tokio::test]
    async fn set_state_and_publish_update_state_and_reach_subscribers() {
        let (ctx, backend, _cancel) = fake_ctx("demo");
        let mut rx = ctx.subscribe();
        let a = EntityId::new("sensor.a").unwrap();
        let b = EntityId::new("sensor.b").unwrap();
        assert!(ctx.state("sensor.a").is_none());

        backend.set_state(&a, "on", Attributes::new());
        assert_eq!(ctx.state("sensor.a").unwrap().state, "on");
        ctx.publish(&b, "off", Attributes::new()).unwrap();
        assert_eq!(ctx.state("sensor.b").unwrap().state, "off");

        for (want, new_state) in [(&a, "on"), (&b, "off")] {
            match rx.recv().await.unwrap() {
                Event::StateChanged {
                    entity_id,
                    old,
                    new,
                } => {
                    assert_eq!(&entity_id, want);
                    assert!(old.is_none());
                    assert_eq!(new.state, new_state);
                }
                other => panic!("unexpected event {other:?}"),
            }
        }
        // `publish` still records into `published`.
        assert_eq!(backend.published.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn default_backend_reads_nothing_and_subscribes_to_a_closed_channel() {
        struct Bare;
        impl CtxBackend for Bare {
            fn publish(
                &self,
                _: &'static str,
                _: &EntityId,
                _: String,
                _: Attributes,
            ) -> Result<(), PublishError> {
                Ok(())
            }
            fn set_health(&self, _: &'static str, _: Health) {}
            fn now(&self) -> jiff::Timestamp {
                jiff::Timestamp::UNIX_EPOCH
            }
            fn add_entities(&self, _: &'static str, _: &[EntityDesc]) -> Result<(), PublishError> {
                Ok(())
            }
            fn kv_get(
                &self,
                _: &'static str,
                _: &str,
            ) -> BoxFuture<'static, Result<Option<Vec<u8>>, PluginError>> {
                Box::pin(async { Ok(None) })
            }
            fn kv_put(&self, _: &'static str, _: &str, _: Vec<u8>) {}
        }
        let ctx = Ctx::new(
            "demo",
            Arc::new(Bare),
            test_http_client(),
            CancellationToken::new(),
        );
        assert!(ctx.state("sensor.a").is_none());
        let mut rx = ctx.subscribe();
        assert_eq!(
            rx.recv().await.unwrap_err(),
            tokio::sync::broadcast::error::RecvError::Closed
        );
    }
}

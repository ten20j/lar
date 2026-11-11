//! A scripted [`DecoApi`] for tests of the plugin (card PL) and of anything else that needs one.
//! It never touches a socket.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;

use crate::model::{Client, DecoUnit, Mac};
use crate::{ApiError, DecoApi};

#[derive(Default)]
struct Script {
    units: Option<Result<Vec<DecoUnit>, ApiError>>,
    /// `None` is the key for "default".
    clients: BTreeMap<Option<Mac>, Result<Vec<Client>, ApiError>>,
    failing: Option<ApiError>,
    calls: Vec<String>,
}

/// A [`DecoApi`] that answers from a script. An answer repeats until it is changed. A call with
/// no script answers `Ok` with an empty list.
#[derive(Default)]
pub struct FakeApi {
    script: Mutex<Script>,
}

impl FakeApi {
    /// An api with an empty script.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Script> {
        // A test that panicked while holding the lock must not hide its own failure.
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `units()` answers from now on.
    pub fn script_units(&self, answer: Result<Vec<DecoUnit>, ApiError>) {
        self.lock().units = Some(answer);
    }

    /// What `clients(unit)` answers from now on (`None` is "default").
    pub fn script_clients(&self, unit: Option<Mac>, answer: Result<Vec<Client>, ApiError>) {
        self.lock().clients.insert(unit, answer);
    }

    /// Every call so far, in order: `units`, `clients aa:bb:cc:dd:ee:ff`, `clients default`, `logout`.
    pub fn calls(&self) -> Vec<String> {
        self.lock().calls.clone()
    }

    /// Makes `units` and `clients` fail with this error until [`FakeApi::heal`].
    pub fn fail_all(&self, error: ApiError) {
        self.lock().failing = Some(error);
    }

    /// Ends [`FakeApi::fail_all`]; the scripted answers come back.
    pub fn heal(&self) {
        self.lock().failing = None;
    }
}

#[async_trait]
impl DecoApi for FakeApi {
    async fn units(&self) -> Result<Vec<DecoUnit>, ApiError> {
        let mut s = self.lock();
        s.calls.push("units".into());
        if let Some(e) = &s.failing {
            return Err(e.clone());
        }
        s.units.clone().unwrap_or(Ok(Vec::new()))
    }

    async fn clients(&self, unit: Option<Mac>) -> Result<Vec<Client>, ApiError> {
        let mut s = self.lock();
        s.calls.push(match unit {
            Some(mac) => format!("clients {mac}"),
            None => "clients default".into(),
        });
        if let Some(e) = &s.failing {
            return Err(e.clone());
        }
        s.clients.get(&unit).cloned().unwrap_or(Ok(Vec::new()))
    }

    async fn logout(&self) {
        self.lock().calls.push("logout".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Connection;

    fn mac(last: u8) -> Mac {
        Mac([0xaa, 0xbb, 0xcc, 0xdd, 0xee, last])
    }

    fn client(last: u8) -> Client {
        Client {
            mac: mac(last),
            name: format!("device {last}"),
            ip: None,
            online: true,
            connection: Connection::Wired,
            interface: "main".into(),
            unit: None,
        }
    }

    #[tokio::test]
    async fn a_scripted_answer_comes_back_and_repeats() {
        let api = FakeApi::new();
        api.script_clients(Some(mac(1)), Ok(vec![client(9)]));
        assert_eq!(api.clients(Some(mac(1))).await.unwrap(), vec![client(9)]);
        assert_eq!(api.clients(Some(mac(1))).await.unwrap(), vec![client(9)]);
        api.script_clients(Some(mac(1)), Ok(vec![]));
        assert!(api.clients(Some(mac(1))).await.unwrap().is_empty());
        assert!(api.units().await.unwrap().is_empty(), "no script: empty");
    }

    #[tokio::test]
    async fn calls_lists_every_call_in_order() {
        let api = FakeApi::new();
        api.units().await.unwrap();
        api.clients(Some(mac(1))).await.unwrap();
        api.clients(None).await.unwrap();
        api.logout().await;
        assert_eq!(
            api.calls(),
            [
                "units",
                "clients aa:bb:cc:dd:ee:01",
                "clients default",
                "logout"
            ]
        );
    }

    #[tokio::test]
    async fn fail_all_then_heal() {
        let api = FakeApi::new();
        api.script_clients(None, Ok(vec![client(2)]));
        api.fail_all(ApiError::Unreachable("down".into()));
        assert_eq!(
            api.clients(None).await,
            Err(ApiError::Unreachable("down".into()))
        );
        assert_eq!(api.units().await, Err(ApiError::Unreachable("down".into())));
        api.heal();
        assert_eq!(api.clients(None).await.unwrap(), vec![client(2)]);
        assert_eq!(api.calls().len(), 3, "failed calls are recorded too");
    }
}

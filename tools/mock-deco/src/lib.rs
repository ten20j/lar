//! A fake TP-Link Deco: its local HTTP API on one loopback port (Phase 4 plan section 5.9).
//! It uses the RSA private keys in `keys` and the `aes`, `cbc` and `md-5` crates directly, and
//! shares no code with `lar-plugin-deco`. It checks every request's signature the way the real
//! Deco must (`k`, `i`, `h`, `s`), so a misreading of the protocol in the plugin fails a test
//! instead of being mirrored here. Bodies: card MK.

pub mod keys;
#[doc(hidden)]
pub mod server;

use std::net::SocketAddr;
use std::sync::Arc;

use tokio::sync::watch;
use tokio::task::JoinHandle;

/// A mock client the Deco reports.
#[derive(Clone, Debug)]
pub struct MockClient {
    /// The MAC as the Deco writes it: `AA-BB-CC-DD-EE-FF`.
    pub mac: String,
    /// The name in plain text; the mock base64-encodes it.
    pub name: String,
    /// The IP address.
    pub ip: String,
    /// Whether the client is online.
    pub online: bool,
    /// For example `wired` or `band5`.
    pub connection_type: String,
    /// For example `main` or `guest`.
    pub interface: String,
}

/// A mock Deco unit.
#[derive(Clone, Debug)]
pub struct MockUnit {
    /// The unit's MAC.
    pub mac: String,
    /// The preset nickname key, for example `living_room`.
    pub nickname: String,
    /// A custom name in plain text; the mock base64-encodes it.
    pub custom_nickname: Option<String>,
    /// The unit's IP address.
    pub ip: String,
    /// Whether it is the main unit.
    pub main: bool,
    /// The model, for example `X55`.
    pub model: String,
}

/// What a test can make the mock do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Answer with this HTTP status and no body.
    Http(u16),
    /// Answer with error code -5002, as an expired session does.
    SessionExpired,
    /// Answer `{"data":""}`.
    EmptyData,
    /// Never answer.
    Hang,
    /// Answer with a body that is not JSON.
    Garbage,
}

/// The running mock.
pub struct MockDeco {
    addr: SocketAddr,
    shared: Arc<server::Shared>,
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl MockDeco {
    /// Listens on 127.0.0.1:0 with this owner password and `attempts` allowed logins.
    pub async fn start(password: &str, attempts: u32) -> anyhow::Result<MockDeco> {
        Self::start_on(SocketAddr::from(([127, 0, 0, 1], 0)), password, attempts).await
    }

    /// Like [`MockDeco::start`], on a given address (the binary uses a fixed port).
    pub async fn start_on(
        addr: SocketAddr,
        password: &str,
        attempts: u32,
    ) -> anyhow::Result<MockDeco> {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let (shutdown, rx) = watch::channel(false);
        let shared = Arc::new(server::Shared::new(password, attempts, rx.clone())?);
        let app = axum::Router::new()
            .fallback(server::handle)
            .with_state(shared.clone());
        let task = tokio::spawn(async move {
            let mut rx = rx;
            let stopping = async move {
                while !*rx.borrow() {
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            };
            if let Err(e) = axum::serve(listener, app)
                .with_graceful_shutdown(stopping)
                .await
            {
                tracing::warn!("mock deco server ended: {e}");
            }
        });
        Ok(MockDeco {
            addr,
            shared,
            shutdown,
            task,
        })
    }

    /// `http://127.0.0.1:PORT`.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Replaces the Deco units.
    pub fn set_units(&self, units: Vec<MockUnit>) {
        self.shared.set_units(units)
    }

    /// Replaces the clients of one unit (`"default"` lists all).
    pub fn set_clients(&self, unit_mac: &str, clients: Vec<MockClient>) {
        self.shared.set_clients(unit_mac, clients)
    }

    /// Makes the next `n` admin requests fail this way.
    pub fn fail_next(&self, n: usize, fault: Fault) {
        self.shared.fail_next(n, fault)
    }

    /// Ends the current session, as another owner login would.
    pub fn kick(&self) {
        self.shared.kick()
    }

    /// Login attempts so far, right or wrong.
    pub fn logins(&self) -> u32 {
        self.shared.logins()
    }

    /// `keys`, `auth`, `login`, `device_list`, `client_list aa-...`, `logout`, in order.
    pub fn requests(&self) -> Vec<String> {
        self.shared.requests()
    }

    /// Every signature problem found ("s was 123, expected 456"); tests assert it is empty.
    pub fn sign_errors(&self) -> Vec<String> {
        self.shared.sign_errors()
    }

    /// Stops listening.
    pub async fn stop(self) {
        // A hung request waits on this signal too, so shutdown cannot stall on it.
        self.shutdown.send_replace(true);
        // The task only ends once open connections finish; do not wait longer than a moment.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), self.task).await;
    }
}

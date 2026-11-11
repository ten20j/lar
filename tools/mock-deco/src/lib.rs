//! A fake TP-Link Deco: its local HTTP API on one loopback port (Phase 4 plan section 5.9).
//! It uses the RSA private keys in `keys` and the `aes`, `cbc` and `md-5` crates directly, and
//! shares no code with `lar-plugin-deco`. It checks every request's signature the way the real
//! Deco must (`k`, `i`, `h`, `s`), so a misreading of the protocol in the plugin fails a test
//! instead of being mirrored here. Bodies: card MK.

pub mod keys;

use std::net::SocketAddr;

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
}

impl MockDeco {
    /// Listens on 127.0.0.1:0 with this owner password and `attempts` allowed logins.
    pub async fn start(password: &str, attempts: u32) -> anyhow::Result<MockDeco> {
        Self::start_on(SocketAddr::from(([127, 0, 0, 1], 0)), password, attempts).await
    }

    /// Like [`MockDeco::start`], on a given address (the binary uses a fixed port).
    pub async fn start_on(
        _addr: SocketAddr,
        _password: &str,
        _attempts: u32,
    ) -> anyhow::Result<MockDeco> {
        todo!("card MK")
    }

    /// `http://127.0.0.1:PORT`.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Replaces the Deco units.
    pub fn set_units(&self, _units: Vec<MockUnit>) {
        todo!("card MK")
    }

    /// Replaces the clients of one unit (`"default"` lists all).
    pub fn set_clients(&self, _unit_mac: &str, _clients: Vec<MockClient>) {
        todo!("card MK")
    }

    /// Makes the next `n` admin requests fail this way.
    pub fn fail_next(&self, _n: usize, _fault: Fault) {
        todo!("card MK")
    }

    /// Ends the current session, as another owner login would.
    pub fn kick(&self) {
        todo!("card MK")
    }

    /// Login attempts so far, right or wrong.
    pub fn logins(&self) -> u32 {
        todo!("card MK")
    }

    /// `keys`, `auth`, `login`, `device_list`, `client_list aa-...`, `logout`, in order.
    pub fn requests(&self) -> Vec<String> {
        todo!("card MK")
    }

    /// Every signature problem found ("s was 123, expected 456"); tests assert it is empty.
    pub fn sign_errors(&self) -> Vec<String> {
        todo!("card MK")
    }

    /// Stops listening.
    pub async fn stop(self) {
        todo!("card MK")
    }
}

# Draft: the HomeKit bridge (for Phase 8)

*Cut out of the Phase 7 plan on 2026-11-14. On that day Jim chose to arm the alarm from the web page only ("I am fine with just arming from web page"), so the HomeKit accessory server moved to Phase 8 with the rest of HomeKit. The text below is the 2026-11-13 draft, unchanged. Its decision numbers (D108–D113) and section numbers (§2.3, §5.6–§5.8) are the old draft's and will be renumbered when the Phase 8 plan is written. Phase 7's alarm panel (`alarm_control_panel.security`, [phase-7-plan.md](phase-7-plan.md) §5.5) is what the Security System accessory maps onto.*

**What Phase 8 must add on top of Phase 7 before these cards can run:**
- `Ctx::call` (dropped from Phase 7, which needs only `state` and `subscribe`). The contract is in "Core additions" below.
- `lar.db` mode 0600, because the bridge's identity and pairings live in `kv` (D110 below).
- `rustix`'s `net` feature, and the crates `lar-homekit` and `lar-plugin-homekit`.

---

## Decisions (2026-11-13 draft numbers)

| # | Decision | Why |
|---|---|---|
| D108 | **HomeKit: one bridge, three accessory types.** A `homekit` plugin runs one bridge accessory ("Lar", category 2). By config it exposes the panel as a **Security System**, door sensors as **Contact Sensors** and leak sensors as **Leak Sensors**, each with Status Tampered and Status Low Battery when the matching Z-Wave entities exist (battery below 20 %). Valid target states are only the configured modes, so the Home app offers Home and Away and no Night. A target write calls the alarm's action with `changed_by: "Apple Home"`; if the alarm refuses, the target snaps back and the alarm's own push explains. An `unavailable` entity answers HomeKit's "no response" status (−70402). Other entity types wait for Phase 8. | Apple Home and Siri are how Jim armed with HA (main plan §4.6). Door and leak tiles come almost for free once the bridge exists. |
| D109 | **HAP scope.** Pair-setup (M1–M6, accessory side, 8-digit setup code), pair-verify (M1–M4), encrypted sessions, `GET /accessories`, `GET`/`PUT /characteristics` with events, `POST /pairings` (add, remove, list; admins only), `POST /identify`. Not built: timed writes (`/prepare`), HomeKit Data Stream, Secure Video, BLE, Thread, Apple's MFi authentication, setup QR codes and NFC (Jim types the code), Bonjour name-conflict probing. | What an iPhone needs to pair and control a bridge; the rest serves cameras, certified accessories and other radios. |
| D110 | **Identity and secrets.** The bridge's pairing id (6 random bytes as `XX:XX:XX:XX:XX:XX`), its Ed25519 seed, the setup code (8 random digits, never one of Apple's forbidden codes), the paired controllers, the accessory ids and the configuration number live in the `homekit` plugin's `kv`, in `lar.db`. **F0 makes `lar.db` and its WAL and SHM files mode 0600**, like `api-token`. The setup code is shown only while unpaired (web UI, `lar homekit code`), never logged. `homekit.reset` forgets every pairing and makes a new identity and code. | The identity must survive restarts, and it changes at run time, so it can't live in hand-written `secrets.yaml`. `lar.db` is 0644 today. |
| D111 | **Lar's own mDNS responder.** HomeKit finds accessories with Bonjour, so Lar must answer for `_hap._tcp`. A small responder in `lar-homekit` shares UDP 5353 with macOS's mDNSResponder through `SO_REUSEADDR` + `SO_REUSEPORT` (rustix's `net` feature; rustix is already a dependency), IPv4 only. It announces PTR, SRV, TXT and A twice at start and whenever the TXT changes (paired or not, configuration number), answers questions for its own names (unicast when asked), and says goodbye (TTL 0) at shutdown. The A record carries the local address the kernel picks for reaching the asker, or `advertise_address` from the config. No probing: the instance name carries 4 hex digits of the pairing id ("Lar 3A1F") and the host name 6 ("Lar-3A1F2B.local"). **The live AirPlay discovery code is not touched;** merging the two DNS codecs is a later cleanup. | No helper process and no `dns-sd` child (main plan §1). Homebridge's responder (ciao) shares 5353 on macOS the same way. Phase 6's AirPlay is live and is the siren; it should not change in this phase. |
| D112 | **Crates.** No new external crates. `rustix` gains the `net` feature. New: `crates/lar-homekit` (the accessory server, mDNS and the HAP data model; a library with no `lar-*` dependency except `lar-hap`), `plugins/alarm` (`lar-plugin-alarm`), `plugins/homekit` (`lar-plugin-homekit`). `lar-hap` stays pure (no tokio, no serde) and gains `ed25519.rs`, `pair_setup.rs` and `pair_verify.rs`, using `ring` for Ed25519 and X25519. `lar-homekit` uses `serde_json` for HAP's JSON. **Size target: at most 300 KB** of release binary for all of it; over the 3 % ratchet, Jim decides (as in Phases 4–6). | Same rules as Phases 5 and 6. Pure protocol code stays in `lar-hap`, so Phase 8 and the AirPlay sender share it. |
| D113 | **HomeKit connections and events.** At most 16 pairings and 16 connections; a 17th connection is closed at once. A connection that hasn't finished pair-verify within 60 s is closed; a verified one stays open (TCP keepalive on). A value change goes to every verified connection that subscribed to it within 100 ms (batched per connection), except the connection whose write caused it. At most one pair-setup at a time (the others get "busy"); after 100 failed tries, pair-setup is refused until the identity is reset. | The HAP specification's limits and rules. |

---

## Facts and crates

### 2.3 HomeKit, in short

From Apple's *HomeKit Accessory Protocol Specification, Non-Commercial Version* (release R2) and HAP-NodeJS (Apache-2.0). These were written down without a fresh reading in this session: **each card checks its facts against those sources, cites them, and reports any difference.**

- **Discovery:** Bonjour `_hap._tcp` with TXT keys `c#` (configuration number, 1–65535, bumped when the accessory layout changes), `ff` 0, `id` (pairing id), `md` (model), `pv` "1.1", `s#` 1, `sf` (1 = not paired, 0 = paired), `ci` (category; 2 = bridge).
- **Pair-setup** (`POST /pair-setup`, `application/pairing+tlv8`): M1 {State 1, Method 0} → M2 {State 2, Salt, PublicKey B} with SRP-6a (user `Pair-Setup`, password the setup code `XXX-XX-XXX`, RFC 5054's 3,072-bit group, SHA-512) → M3 {State 3, PublicKey A, Proof} → M4 {State 4, Proof} → M5 {State 5, EncryptedData} → M6 {State 6, EncryptedData}. M5 and M6 are sealed with ChaCha20-Poly1305 under HKDF(K, `Pair-Setup-Encrypt-Salt`, `Pair-Setup-Encrypt-Info`), nonces `PS-Msg05` and `PS-Msg06` (4 zero bytes, then the 8 ASCII bytes). Inside: Identifier, PublicKey (Ed25519) and Signature over X ‖ pairing id ‖ public key, where X is HKDF(K, `Pair-Setup-Controller-Sign-Salt`, `…-Info`) for the controller and HKDF(K, `Pair-Setup-Accessory-Sign-Salt`, `…-Info`) for the accessory. An accessory that is already paired answers M1 with Error 6 (Unavailable); a wrong code gives Error 2 (Authentication) at M4; after 100 failures, Error 5 (MaxTries).
- **Pair-verify** (`POST /pair-verify`): M1 {State 1, PublicKey: controller's X25519} → M2 {State 2, PublicKey: accessory's X25519, EncryptedData {Identifier, Signature over accessory key ‖ pairing id ‖ controller key}} sealed under HKDF(shared, `Pair-Verify-Encrypt-Salt`, `Pair-Verify-Encrypt-Info`) with nonce `PV-Msg02` → M3 {State 3, EncryptedData {Identifier, Signature over controller key ‖ controller id ‖ accessory key}}, nonce `PV-Msg03` → M4 {State 4} or Error 2. Then every byte is framed as in Phase 6 (2-byte little-endian length as AAD, at most 1,024 bytes, 16-byte tag, 64-bit little-endian counter nonce): the accessory writes with HKDF(shared, `Control-Salt`, `Control-Read-Encryption-Key`) and reads with `Control-Write-Encryption-Key`.
- **TLV types:** Method 0x00, Identifier 0x01, Salt 0x02, PublicKey 0x03, Proof 0x04, EncryptedData 0x05, State 0x06, Error 0x07, Signature 0x0A, Permissions 0x0B, Flags 0x13, Separator 0xFF. Methods: 0 pair-setup, 1 pair-setup with MFi auth, 2 pair-verify, 3 add pairing, 4 remove pairing, 5 list pairings.
- **HTTP:** HTTP/1.1 with keep-alive; `application/hap+json`. Status 200, 204, 207 (some items failed), 400, 404, 470 (not verified), 500. HAP item statuses: 0 ok, −70401 insufficient privileges, −70402 no response, −70403 busy, −70404 read only, −70405 write only, −70406 no notifications, −70407 out of resources, −70408 timed out, −70409 doesn't exist, −70410 invalid value. Events go out as `EVENT/1.0 200 OK` messages with a JSON body.
- **Types used** (short UUIDs, hex): services Accessory Information 3E, Protocol Information A2, Security System 7E, Contact Sensor 80, Leak Sensor 83; characteristics Identify 14, Manufacturer 20, Model 21, Name 23, Serial Number 30, Firmware Revision 52, Version 37, Security System Current State 66 (0 stay/home, 1 away, 2 night, 3 disarmed, 4 triggered), Security System Target State 67 (0 stay/home, 1 away, 2 night, 3 disarm), Status Fault 77, Status Tampered 7A, Status Low Battery 79, Contact Sensor State 6A (0 closed, 1 open), Leak Detected 70.

| Need | Where it comes from | Decision |
|---|---|---|
| Ed25519 sign and verify | `ring::signature::{Ed25519KeyPair, ED25519}` (ring 0.17, already linked); a key pair from a 32-byte seed is deterministic, so RFC 8032's vectors apply | `lar-hap::ed25519` (F0) |
| X25519 | `ring::agreement` (already used by Phase 5's S2); ring only makes ephemeral keys from its own random source | pair-verify; tests are round trips plus the real iPhone (L1) |
| A socket that shares UDP 5353 | `rustix` 1 with the `net` feature (`socket`, `sockopt::set_socket_reuseport`, `bind`, IP multicast membership), then `std::net::UdpSocket::from(OwnedFd)` and tokio's `from_std`; no `unsafe` | MD |
| HAP's JSON | `serde_json` (already in the workspace) | `lar-homekit` only |

---

## Core additions (left out of Phase 7)

```rust
// lar-plugin-api, ctx.rs
impl Ctx {
    /// Calls any action, routed as an automation's call is (entity actions go to the target's
    /// owner, D1), with core's 30 s limit. Don't await it inside `setup`.
    pub async fn call(&self, call: ActionCall) -> Result<serde_json::Value, PluginError>;
}
pub trait CtxBackend {
    /* … */
    /// Default: an error saying calls aren't available here.
    fn call(&self, call: ActionCall) -> BoxFuture<'static, Result<serde_json::Value, PluginError>>;
}
```

- **`CoreBackend`** routes `call` through `OnceLock<Weak<ActionRegistry>>`, which `Supervisor::start` fills right after building the registry. Before that (or after the registry is gone), `call` fails with "actions are not ready". `DispatchError::Plugin(e)` passes through; `UnknownAction`, `NoTarget`, `UnknownEntity` and `NotSupported` become `PluginError::BadData(message)`; `Timeout` and `Panicked` become `PluginError::Other`.
- **`lar.db` mode (D110):** before `lar_store::open`, and again after it, `serve.rs` sets `lar.db`, `lar.db-wal` and `lar.db-shm` (each that exists) to 0600. `history.db` holds nothing secret and is left alone.
- `FakeBackend` also gains `calls: Mutex<Vec<ActionCall>>` and `on_call(handler)`, a closure that answers each call (default: `Ok(json!({}))`).
- Test (`crates/lar-core/tests/ctx_reach.rs`): plugin B's `ctx.call` of plugin A's entity action returns A's response; an unknown action gives `BadData`; a call made from B's `run` works; `call` on a backend whose registry is gone gives an error, not a panic.
- Test (`crates/lar/tests/store_mode.rs`): after a short `lar serve --exit-when-ready` on a temp config, `lar.db` (and `-wal`/`-shm` if present) are 0600, also when `lar.db` was 0644 before.

---

## Contracts

### 5.6 `lar-hap`: Ed25519 and accessory-side pairing

```rust
// ed25519.rs (F0, in full; RFC 8032 vectors in tests/ed25519.rs)
pub struct SigningKey { /* ring Ed25519KeyPair and the seed */ }   // Debug: "SigningKey(<redacted>)"
impl SigningKey {
    pub fn from_seed(seed: &[u8; 32]) -> SigningKey;
    pub fn generate(rng: &dyn Random) -> (SigningKey, [u8; 32]);      // the key and its seed, to save
    pub fn public(&self) -> [u8; 32];
    pub fn sign(&self, msg: &[u8]) -> [u8; 64];
}
pub fn verify(public: &[u8; 32], msg: &[u8], sig: &[u8]) -> bool;

// pair_setup.rs (F0 signatures, PS bodies)
pub struct AccessoryKeys { pub pairing_id: String, pub key: SigningKey }   // "AB:CD:EF:01:23:45"
#[derive(Clone, Debug, PartialEq, Eq)] pub struct NewController { pub id: String, pub public: [u8; 32] }
pub struct SetupServer { /* SrpServer, expected state, failures */ }        // redacting Debug
impl SetupServer {
    pub fn new(setup_code: &str) -> SetupServer;                            // "031-45-154"
    /// One POST /pair-setup body in, the reply body out; after a good M5, the new controller (admin).
    pub fn handle(&mut self, body: &[u8], keys: &AccessoryKeys, paired: bool, rng: &dyn Random)
        -> (Vec<u8>, Option<NewController>);
    pub fn failures(&self) -> u32;                                          // MaxTries after 100
    pub fn in_progress(&self) -> bool;                                      // between M1 and M6
}
pub struct SetupClient { /* controller side, for tests and the in-process controller */ }
impl SetupClient {
    pub fn new(setup_code: &str, controller_id: &str, key: SigningKey) -> SetupClient;
    pub fn m1(&mut self) -> Vec<u8>;
    pub fn m3(&mut self, m2: &[u8], rng: &dyn Random) -> Result<Vec<u8>, PairingError>;
    pub fn m5(&mut self, m4: &[u8]) -> Result<Vec<u8>, PairingError>;
    pub fn finish(&mut self, m6: &[u8]) -> Result<(String, [u8; 32]), PairingError>;   // accessory id, key
}

// pair_verify.rs (F0 signatures, PV bodies)
pub trait Controllers { fn key(&self, id: &str) -> Option<([u8; 32], bool)>; }          // public key, admin
pub struct Verified { pub controller_id: String, pub admin: bool, pub keys: KeyPair }     // accessory side: write = Control-Read key
pub struct VerifyServer { /* ephemeral X25519 secret, transcript */ }                    // redacting Debug
impl VerifyServer {
    pub fn new() -> VerifyServer;
    pub fn handle(&mut self, body: &[u8], keys: &AccessoryKeys, controllers: &dyn Controllers)
        -> (Vec<u8>, Option<Verified>);
}
pub struct VerifyClient { /* controller side */ }
impl VerifyClient {
    pub fn new(controller_id: &str, key: SigningKey, accessory_public: [u8; 32]) -> VerifyClient;
    pub fn m1(&mut self) -> Vec<u8>;
    pub fn m3(&mut self, m2: &[u8]) -> Result<Vec<u8>, PairingError>;
    pub fn finish(&mut self, m4: &[u8]) -> Result<KeyPair, PairingError>;   // controller side: write = Control-Write key
}
```

`PairingError` is Phase 6's, extended with `BadSignature` and `UnknownController` (F0 adds the variants).

### 5.7 `lar-homekit`: the accessory server

```rust
// lib.rs (F0, in full)
pub mod types; pub mod http; pub mod db; pub mod mdns; pub mod server; mod conn;
#[doc(hidden)] pub mod testing;
#[derive(Clone)] pub struct Identity { pub pairing_id: String, pub seed: [u8; 32], pub setup_code: String }  // redacting Debug
impl Identity { pub fn generate(rng: &dyn lar_hap::Random) -> Identity; }   // D110: id, seed, a valid code
pub fn setup_code_valid(code: &str) -> bool;    // "ddd-dd-ddd" and not 000-00-000 … 999-99-999, 123-45-678, 876-54-321
#[derive(Clone, Debug, PartialEq, Eq)] pub struct Pairing { pub id: String, pub public: [u8; 32], pub admin: bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct HapStatus(pub i32);   // −70401 … −70410; consts in types.rs
#[derive(Debug, thiserror::Error)] pub enum HapError { #[error("cannot listen on port {0}: {1}")] Listen(u16, String), #[error("mDNS: {0}")] Mdns(String), #[error("{0}")] Other(String) }

// types.rs (F0, in full): the §2.3 type numbers as consts, Format { Bool, Uint8, Uint32, Int, Float, String },
// Perms bits { pr, pw, ev, aa, tw, hd, wr }, and the HapStatus consts.

// db.rs (F0 signatures, AD bodies)
#[derive(Clone, Debug, PartialEq)] pub enum Value { Bool(bool), Int(i64), Float(f64), Text(String), Unreachable }
#[derive(Clone, Debug, PartialEq)] pub struct Characteristic { pub iid: u64, pub kind: u32, pub format: Format, pub perms: Perms, pub valid_values: Option<Vec<u8>>, pub min: Option<f64>, pub max: Option<f64>, pub value: Value }
#[derive(Clone, Debug, PartialEq)] pub struct Service { pub iid: u64, pub kind: u32, pub primary: bool, pub characteristics: Vec<Characteristic> }
#[derive(Clone, Debug, PartialEq)] pub struct Accessory { pub aid: u64, pub services: Vec<Service> }
pub fn bridge(name: &str, pairing_id: &str, model: &str, firmware: &str) -> Accessory;     // aid 1
pub fn security_system(aid: u64, name: &str, targets: &[u8]) -> Accessory;                 // §5.8 iids
pub fn contact_sensor(aid: u64, name: &str) -> Accessory;
pub fn leak_sensor(aid: u64, name: &str) -> Accessory;
pub struct Database { /* accessories by aid */ }
impl Database {
    pub fn new(accessories: Vec<Accessory>) -> Result<Database, String>;   // aids unique, iids unique per accessory
    pub fn accessories_json(&self) -> serde_json::Value;
    pub fn layout_hash(&self) -> [u8; 8];                                   // types, iids, perms, formats; never values
    pub fn read(&self, ids: &[(u64, u64)], flags: ReadFlags) -> (u16, serde_json::Value);   // 200 or 207
    pub fn check_writes(&self, body: &[u8]) -> Result<Vec<WriteItem>, HapStatus>;           // parsed, unvalidated items
    pub fn validate(&self, item: &WriteItem) -> Result<(), HapStatus>;
    pub fn set(&mut self, aid: u64, iid: u64, value: Value) -> bool;                        // true if it changed
    pub fn event_json(&self, changed: &[(u64, u64)]) -> serde_json::Value;
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub struct ReadFlags { pub meta: bool, pub perms: bool, pub kind: bool, pub ev: bool }
#[derive(Clone, Debug, PartialEq)] pub struct WriteItem { pub aid: u64, pub iid: u64, pub value: Option<serde_json::Value>, pub ev: Option<bool> }

// http.rs (F0 signatures, HT bodies)
#[derive(Clone, Debug, PartialEq, Eq)] pub struct Request { pub method: String, pub path: String, pub query: Vec<(String, String)>, pub headers: Vec<(String, String)>, pub body: Vec<u8> }
pub fn parse_request(buf: &[u8]) -> Result<Option<(Request, usize)>, HttpError>;   // head ≤ 8 KiB, body ≤ 64 KiB
pub fn response(status: u16, content_type: Option<&str>, body: &[u8]) -> Vec<u8>;
pub fn event(body: &[u8]) -> Vec<u8>;                                               // EVENT/1.0 200 OK
pub fn parse_ids(text: &str) -> Result<Vec<(u64, u64)>, HttpError>;                 // "1.10,2.11"
#[derive(Clone, Debug, thiserror::Error, PartialEq)] pub enum HttpError { #[error("malformed: {0}")] Malformed(&'static str), #[error("too large")] TooLarge, #[error("unsupported: {0}")] Unsupported(&'static str) }

// mdns.rs (F0 signatures, MD bodies)
#[derive(Clone, Debug, PartialEq, Eq)] pub struct Advert { pub instance: String, pub host: String, pub port: u16, pub txt: Vec<(String, String)> }
pub fn hap_txt(pairing_id: &str, config_number: u32, paired: bool, model: &str) -> Vec<(String, String)>;   // ci=2
#[derive(Clone, Debug, PartialEq, Eq)] pub struct Question { pub name: String, pub qtype: u16, pub unicast: bool }
pub fn parse_questions(packet: &[u8]) -> Result<Vec<Question>, DnsError>;          // ignores answers; caps like Phase 6's DS
pub fn announcement(advert: &Advert, addr: Ipv4Addr, ttl_scale: u32) -> Vec<u8>;  // ttl_scale 0 = goodbye
pub fn answer(advert: &Advert, addr: Ipv4Addr, questions: &[Question]) -> Option<Vec<u8>>;
#[async_trait] pub trait Transport: Send + Sync {
    async fn recv(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddrV4)>;
    async fn send(&self, packet: &[u8], to: SocketAddrV4) -> std::io::Result<()>;
    fn local_addr_for(&self, peer: Ipv4Addr) -> Option<Ipv4Addr>;   // the UDP-connect trick
}
pub fn shared_socket() -> Result<Arc<dyn Transport>, HapError>;       // UDP 5353, SO_REUSEADDR + SO_REUSEPORT, joined to 224.0.0.251
pub struct Responder { /* task handle, watch::Sender<Advert> */ }
impl Responder {
    pub fn start(advert: Advert, fixed_addr: Option<Ipv4Addr>, transport: Arc<dyn Transport>, cancel: CancellationToken) -> Responder;
    pub fn update(&self, advert: Advert);                              // re-announces twice
    pub async fn stop(self);                                           // goodbye, then returns
}

// server.rs (F0 signatures, SV bodies)
#[derive(Clone, Debug)] pub struct ServerConfig { pub name: String, pub port: u16, pub model: String, pub firmware: String, pub mdns: bool, pub advertise_address: Option<Ipv4Addr>, pub unverified_timeout: Duration /* 60 s */ }
#[derive(Clone, Debug, PartialEq)] pub struct Write { pub aid: u64, pub iid: u64, pub value: Value, pub controller: String }
#[async_trait] pub trait WriteHandler: Send + Sync { async fn write(&self, w: Write) -> Result<(), HapStatus>; async fn identify(&self) {} }
pub trait Persist: Send + Sync { fn pairings(&self, pairings: &[Pairing]); fn config_number(&self, hash: [u8; 8], number: u32); }
#[derive(Clone, Debug, PartialEq)] pub struct ServerStatus { pub paired: bool, pub pairings: Vec<(String, bool)>, pub connections: usize, pub config_number: u32, pub port: u16 }
pub struct Server { /* Arc inner */ }
impl Server {
    pub async fn start(cfg: ServerConfig, identity: Identity, pairings: Vec<Pairing>, saved: Option<([u8; 8], u32)>,
                       accessories: Vec<Accessory>, handler: Arc<dyn WriteHandler>, persist: Arc<dyn Persist>,
                       cancel: CancellationToken) -> Result<Server, HapError>;
    pub fn update(&self, aid: u64, iid: u64, value: Value);    // stores it; events to subscribers (D113)
    pub fn status(&self) -> ServerStatus;
    pub async fn reset(&self, identity: Identity);             // drops pairings and connections; unpaired again
    pub async fn shutdown(self);                               // closes connections, mDNS goodbye; within 1 s
}

// testing.rs (F0 signatures, SV bodies): an in-process iOS-like controller over TCP
pub struct Controller { /* TcpStream, FramedSession after verify, cseq */ }
impl Controller {
    pub async fn pair(addr: SocketAddr, setup_code: &str, id: &str) -> anyhow::Result<(Controller, SigningKey, [u8; 32])>;
    pub async fn verify(addr: SocketAddr, id: &str, key: &SigningKey, accessory_public: [u8; 32]) -> anyhow::Result<Controller>;
    pub async fn get(&mut self, path: &str) -> anyhow::Result<(u16, serde_json::Value)>;
    pub async fn put(&mut self, path: &str, body: serde_json::Value) -> anyhow::Result<(u16, serde_json::Value)>;
    pub async fn pairings(&mut self, tlv: Vec<u8>) -> anyhow::Result<Vec<u8>>;
    pub async fn next_event(&mut self, within: Duration) -> anyhow::Result<serde_json::Value>;
}
```

### 5.8 The HomeKit plugin

```yaml
# plugins/homekit.yaml (Jim's; F0's config.rs parses it)
name: Lar                     # the bridge's name in Apple Home; 1–64 characters
port: 51827                   # TCP port for HomeKit controllers
mdns: true                    # false only in tests and CI
# advertise_address: 192.168.68.86   # only if the automatic address is wrong
expose:
  - alarm_control_panel.security
  - binary_sensor.front_door
  - binary_sensor.garage_side_door
  - binary_sensor.garage_front_door
  - binary_sensor.master_sliding_door
  - binary_sensor.family_sliding_door
  - binary_sensor.kitchen_sink_leak
  - binary_sensor.water_heater_leak
```

Validation: `expose` has 1–64 entries, no duplicates, and each is `alarm_control_panel.*` or `binary_sensor.*` (anything else: "HomeKit shows the alarm and door and leak sensors in this phase; other types come in Phase 8"). Port 1024–65535.

```rust
// plugins/homekit/src/lib.rs (F0): the seam
#[async_trait]
pub trait HapBridge: Send + Sync + 'static {
    async fn start(&self, cfg: ServerConfig, identity: Identity, pairings: Vec<Pairing>, saved: Option<([u8; 8], u32)>,
                   accessories: Vec<Accessory>, handler: Arc<dyn WriteHandler>, persist: Arc<dyn Persist>,
                   cancel: CancellationToken) -> Result<(), HapError>;
    fn update(&self, aid: u64, iid: u64, value: Value);
    fn status(&self) -> Option<ServerStatus>;
    async fn reset(&self, identity: Identity);
    async fn shutdown(&self);
}
// fake.rs (F0, in full): FakeBridge records every call, lets a test play a controller's write through the
// handler and a pairing through the persist callback, and can be told to fail `start`.
```

**Mapping (HP):**

| Lar entity | Accessory | Characteristic iids and values |
|---|---|---|
| bridge | aid 1: Accessory Information (iid 1; Identify 2, Manufacturer 3 "Lar", Model 4 "Lar", Name 5, Serial Number 6 = pairing id, Firmware Revision 7 = Lar's version), Protocol Information (iid 8; Version 9 "1.1.0") | fixed |
| `alarm_control_panel.*` | Security System: Accessory Information iids 1–7, then service iid 8: Name 9, Current State 10, Target State 11, Status Fault 12, Status Tampered 13 | current: `disarmed`/`arming` 3, `armed_home` 0, `armed_away` 1, `armed_night` 2, `pending` the armed mode's value, `triggered` 4. Target: `disarmed` 3; otherwise the `mode` attribute's value (home 0, away 1, night 2); `triggered` from a panic while disarmed 3. Valid target values: the panel's `modes` plus 3. Fault 1 when `unavailable_sensors` isn't empty. Tampered 1 when the tamper entity of any exposed door is on. |
| `binary_sensor.*` with `device_class` door, window, opening or garage_door | Contact Sensor: service iid 8: Name 9, Contact Sensor State 10, Status Low Battery 11, Status Tampered 12 | `on` 1, `off` 0 |
| `binary_sensor.*` with `device_class` moisture | Leak Sensor: same iids, Leak Detected 10 | `on` 1, `off` 0 |

- The companion entities are found by name: for `binary_sensor.<base>` or `binary_sensor.<base>_leak`, the tamper is `binary_sensor.<base>_tamper` and the battery `sensor.<base>_battery`. Low battery is 1 below 20 %. A missing companion leaves its characteristic at 0.
- Any `unavailable`, `unknown` or missing entity makes its main characteristic `Unreachable` (−70402 on read).
- An exposed entity with another `device_class` (or none) is skipped, and health turns `Degraded` naming it.
- **Writes:** Target State 0 → `alarm_control_panel.alarm_arm_home`, 1 → `alarm_arm_away`, 2 → `alarm_arm_night`, 3 → `alarm_disarm`, each aimed at the panel with `changed_by: "Apple Home"`. The write returns OK once the call returns; if the call fails, the plugin sets the target back to its mapped value, so the Home app snaps back.
- **`kv` keys:** `identity` (pairing id, seed and setup code, hex and text), `pairings`, `aids` (entity id → aid; never reused; the next aid is one more than the largest ever used), `config` (layout hash, number).
- **Actions:** `homekit.status` → `{"paired", "setup_code" (only while unpaired), "pairings": [{"id": <first 8 characters>, "admin"}], "accessories": [{"aid", "entity", "type"}], "port", "connections", "config_number"}`. `homekit.reset` → a new identity and code, `reset` on the bridge, `{"setup_code": ...}`.
- **Health:** `Ok` "paired; 8 accessories"; `Degraded` "not paired yet: `lar homekit code` shows the setup code"; `Degraded` naming skipped entities; `Down` "cannot listen on port 51827: …".

---

## Rules that only the HomeKit cards need

   - Apple's *HomeKit Accessory Protocol Specification, Non-Commercial Version*, release R2 (pairing, sessions, HTTP, JSON, characteristics, Bonjour).
   - **HAP-NodeJS** (Apache-2.0), mainly `src/lib/HAPServer.ts`, `src/lib/util/eventedhttp.ts`, `src/lib/model/AccessoryInfo.ts`, `src/lib/definitions/`; **HAP-python** (Apache-2.0), mainly `pyhap/hap_handler.py`, `pyhap/hap_protocol.py`; **ciao** (MIT) for responder behaviour on macOS. Read each at its current default branch and **write the commit hash you read in your report**.
- SRP math (`SetupServer::handle` for M1–M4) only inside `tokio::task::spawn_blocking` (D81); Ed25519 and X25519 are fast enough to run inline.
- SRP private values, the session key, every derived key, the Ed25519 seed, X25519 secrets and the setup code never appear in logs, errors, health reasons, `Debug` output or test snapshots (the setup code appears only in `homekit.status` while unpaired, and in `lar homekit code`).
- No multicast in tests: the responder's tests use a fake `Transport`. Random bytes come from `FixedRandom` where the code takes a `&dyn Random`.

---

## Foundation tests (were in F0)

  - `tests/ed25519.rs`: RFC 8032 §7.1 tests 1, 2 and 3: the public key and the signature match byte for byte; `verify` is true, and false with one flipped bit in the message, the signature or the key; a 63-byte signature is false; `Debug` shows no seed bytes.
  - `lar-homekit/tests/lib.rs`: `Identity::generate` with `FixedRandom`: the pairing id matches `^([0-9A-F]{2}:){5}[0-9A-F]{2}$`; 10,000 generated codes are all `setup_code_valid`; `setup_code_valid` rejects "111-11-111", "123-45-678", "876-54-321", "12345678" and "12-345-678" and accepts "031-45-154"; `Debug` of `Identity` shows neither seed nor code.
  - `plugins/homekit/tests/schema.rs`: the §5.8 example parses; defaults (name "Lar", port 51827, `mdns` true); `validate` rejects port 80 and 0, an empty or 65-character name, an empty `expose`, a duplicate, `light.kitchen` (with the Phase 8 message) and `advertise_address: "::1"`.

---

## Cards

### PS: Pair-setup, both sides

- **Needs:** F0. **Owns:** `lar-hap` `pair_setup.rs` (bodies), `tests/pair_setup.rs`, `tests/fixtures/pair_setup/*`.
- **Build:** §2.3 and §5.6, from the HAP specification's pair-setup section (cite it). The SRP side reuses Phase 6's `SrpServer`/`SrpClient` with user `Pair-Setup` and the code as the password. M5/M6 use `lar_hap::cipher::{seal, open}` with the 12-byte nonces and HKDF from `kdf.rs`. Accept M1's items in any order, with or without Flags, and Method 0 or 1 (no MFi: treat 1 as 0). After any error reply, the server goes back to waiting for M1. Count failures only on a wrong proof at M3. `in_progress` is true from M2 until M6 or an error.
- **Tests:**
  1. A full exchange `SetupClient` ↔ `SetupServer` through the TLV bytes, code "031-45-154", `FixedRandom` for SRP: the client ends with the accessory's pairing id and key; the server returns exactly one `NewController` with the controller's id and key.
  2. M2 has State 2, a 16-byte Salt and a 384-byte PublicKey (as two TLV fragments, 255 + 129).
  3. A wrong code: M4 is Error 2; `failures()` is 1. After 100 failures, even the right code gets Error 5 at M2.
  4. `paired: true`: M2 is Error 6, no SRP work done.
  5. M5 with one ciphertext bit flipped → M6 Error 2, no controller. M5 that decrypts but carries a bad signature → Error 2.
  6. M3 before M1, and M5 before M3 → Error 1; then a fresh M1 works.
  7. HKDF of a fixed 64-byte K with the three pair-setup salt/info pairs matches `tests/fixtures/pair_setup/hkdf.txt`, made by a 10-line Python script with only `hmac` and `hashlib` (run with `python3 -I`; script and output in the file).
  8. M6's signature verifies with `ed25519::verify` over AccessoryX ‖ pairing id ‖ public key, computed in the test from the fixture's AccessoryX.
  9. `Debug` of `SetupServer`, `SetupClient` and `AccessoryKeys` shows no key bytes and not the code.
- **Size:** about 450 lines plus tests.

### PV: Pair-verify, both sides

- **Needs:** F0. **Owns:** `lar-hap` `pair_verify.rs` (bodies), `tests/pair_verify.rs`.
- **Build:** §2.3 and §5.6, from the specification's pair-verify section. X25519 from `ring::agreement` (an ephemeral key from ring's own random source, as in Phase 5). The accessory's `KeyPair` writes with `Control-Read-Encryption-Key` and reads with `Control-Write-Encryption-Key`; the client's is the mirror.
- **Tests:**
  1. A full exchange with a known controller: `Verified` carries its id and admin flag; the client's `KeyPair` mirrors the server's (`client.write == server.read` and back).
  2. A `FramedSession` on each side, from those keys, round-trips 3,000 bytes both ways.
  3. M3 from a controller id the server doesn't know → M4 Error 2, no `Verified`.
  4. M3 with a bad signature → Error 2.
  5. The client rejects an M2 whose encrypted data or accessory signature was changed (`BadSignature` or `Auth`).
  6. M3 before M1 → Error 1.
  7. Two verifications by the same controller give different session keys.
  8. `Debug` of `VerifyServer`, `VerifyClient` and `Verified` shows no key bytes.
  9. HKDF for `Pair-Verify-Encrypt-*` and both `Control-*` keys of a fixed 32-byte shared secret match a Python-made fixture, as in PS test 7.
- **Size:** about 350 lines plus tests.

### AD: The accessory database and HAP JSON

- **Needs:** F0. **Owns:** `lar-homekit` `db.rs` (bodies), `tests/db.rs`, `tests/fixtures/db/*`.
- **Build:** §5.7 and the §5.8 table. JSON per the specification: `type` as the short uppercase hex string ("7E"), `perms` as the spec's strings, `format` names, `valid-values` only when set. Bools are written as `true`/`false`; writes accept `true`, `false`, 0 and 1 for bool. `Unreachable` reads as status −70402. `read` returns 200 when every item worked, else 207 with a `status` on every item. Writes: unknown id → −70409; no `pw` → −70404; wrong type or not in valid values or out of min/max → −70410; `ev` on a characteristic without `ev` → −70406.
- **Tests:**
  1. `bridge("Lar", "AB:CD:EF:01:23:45", "Lar", "0.1.0")` as JSON equals `tests/fixtures/db/bridge.json` (compared as `serde_json::Value`).
  2. `security_system(2, "Security", &[0, 1, 3])`: the iids, types, perms, formats and `valid-values` [0, 1, 3] on Target State; Current State's valid values are [0, 1, 3, 4].
  3. `contact_sensor` and `leak_sensor` match their fixtures.
  4. `Database::new` rejects a duplicate aid and a duplicate iid within one accessory.
  5. `read([(2,10), (9,9)])` → 207, with −70409 on the second; with an `Unreachable` value → −70402; all good → 200 without `status` fields.
  6. `ReadFlags` add `perms`, `type`, `ev` and the meta fields (format, min/max, valid-values) only when asked.
  7. Writes: target 1 → ok; 2 when valid values are [0, 1, 3] → −70410; "1" as a string → −70410; Current State → −70404; `ev: true` on Name → −70406; a mixed batch keeps each item's own result.
  8. `layout_hash`: changing only values keeps it; adding a characteristic or changing perms changes it.
  9. `set` returns false for the same value; `event_json` lists only the given ids with their values.
  10. 10,000 random byte strings and 1,000 random JSON documents (from `FixedRandom`) into `check_writes` never panic.
- **Size:** about 650 lines plus fixtures.

### HT: The HTTP codec

- **Needs:** F0. **Owns:** `lar-homekit` `http.rs` (bodies), `tests/http.rs`.
- **Build:** §5.7. HTTP/1.1 requests only (controllers never send responses to an accessory). Header names compare without regard to case; no `Content-Length` means no body; `Transfer-Encoding: chunked` → `Unsupported`. Responses always carry `Content-Length` (0 for 204) and use `HTTP/1.1`. The query string is split on `&` and `=` without percent-decoding beyond `%2C` (commas).
- **Tests:**
  1. `POST /pair-setup HTTP/1.1` with a 6-byte body: method, path, headers and body; the same split over 3 calls (`Ok(None)` until complete); two requests back to back (bytes used = the first's length).
  2. `GET /characteristics?id=1.10,2.11&ev=1&meta=1`: path and query pairs; `parse_ids` gives [(1,10), (2,11)]; "1.x", "", "1" and "1.2.3" are errors; ids above `u64::MAX` are errors.
  3. A 9 KiB head → `TooLarge`; `Content-Length: 70000` → `TooLarge`; chunked → `Unsupported`; a bad request line → `Malformed`.
  4. Exact bytes: `response(204, None, b"")` = `HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n`; 200 with `application/hap+json`; 207 "Multi-Status"; 470 "Connection Authorization Required"; `event(b"{}")` = `EVENT/1.0 200 OK\r\nContent-Type: application/hap+json\r\nContent-Length: 2\r\n\r\n{}`.
  5. `header("content-length")` finds `Content-Length`.
  6. 10,000 random inputs never panic.
- **Size:** about 300 lines.

### MD: The mDNS responder

- **Needs:** F0. **Owns:** `lar-homekit` `mdns.rs` (bodies), `tests/mdns.rs`.
- **Build:** §5.7 and D111, from RFC 6762 and 6763 (cite sections). Names: `<instance>._hap._tcp.local`, `_hap._tcp.local`, `_services._dns-sd._udp.local`, `<host>`. Records: PTR (shared, TTL 4500), SRV and TXT (unique, TTL 4500 for TXT, 120 for SRV, cache-flush bit set), A (unique, TTL 120, cache-flush). An announcement is a response (QR=1, AA=1) with all five records. `answer` replies to PTR questions for the service and the services list (with SRV, TXT and A as additional records), to SRV/TXT/ANY for the instance and to A/ANY for the host; names compare without regard to case; questions for anything else give None. A question with the QU bit is answered by unicast to the asker; others by multicast to 224.0.0.251:5353. The same answer isn't sent to the multicast group more than once a second. `Responder::start` announces twice, 1 s apart; `update` does the same with the new TXT; `stop` sends one announcement with TTL 0. `shared_socket` uses rustix: `socket(INET, DGRAM)`, `SO_REUSEADDR`, `SO_REUSEPORT`, bind `0.0.0.0:5353`, join 224.0.0.251 on `INADDR_ANY`, multicast TTL 255 and loopback on; then `std::net::UdpSocket::from(OwnedFd)` and tokio. `local_addr_for(peer)`: a throwaway UDP socket `connect`ed to the peer, then its `local_addr`.
- **Tests** (fake `Transport` with paused time):
  1. `hap_txt("AB:CD:EF:01:23:45", 3, false, "Lar")` = c#=3, ff=0, id=AB:CD:EF:01:23:45, md=Lar, pv=1.1, s#=1, sf=1, ci=2; with `paired: true`, sf=0.
  2. `announcement` for a fixed advert and 192.168.68.86 equals a hand-written golden byte string (each field commented with its RFC 1035 meaning in the test); with `ttl_scale` 0 every TTL is 0.
  3. `parse_questions` of hand-built queries: one PTR question with QU set; three questions with a compression pointer; a pointer loop, a forward pointer and a 64-byte label are errors; 1,000 random packets never panic.
  4. `answer`: PTR for `_hap._tcp.local` → PTR plus SRV, TXT and A; PTR for `_HAP._TCP.local` (case) → the same; PTR for `_airplay._tcp.local` → None; SRV for the instance → SRV plus A; A for the host → A.
  5. Responder: two announcements at 0 s and 1 s after start; a multicast query → one multicast answer; a QU query → a unicast answer to the asker; the same query twice within 1 s → one answer; `update` → two new announcements with the new TXT; `stop` → a goodbye, and the task ends within 1 s.
  6. `fixed_addr` set: the A record carries it, whatever `local_addr_for` says.
  7. `#[ignore] mdns_live`: starts a `Responder` on `shared_socket()` for instance "Lar Test 0000", runs `dns-sd -B _hap._tcp` for 3 s and checks the instance is listed, then `dns-sd -L "Lar Test 0000" _hap._tcp` shows the TXT. The orchestrator runs it after merging (silent).
- **Size:** about 650 lines.

### HP: The HomeKit plugin

- **Needs:** F0. **Owns:** `plugins/homekit/src/lib.rs` (bodies), `src/mapping.rs`, `src/real.rs`, `src/plugin_tests.rs`.
- **Build:** §5.8 and D108–D110.
  - `setup` validates the config, subscribes (`ctx.subscribe()`, the receiver kept for the first `run`) and declares the actions `homekit.status` and `homekit.reset`. It declares no entities.
  - `run`: loads or makes the identity (`kv`); loads pairings, aids and the saved hash and number; builds the accessories from the current states (`ctx.state`) and the mapping; starts the bridge with a `WriteHandler` (writes → `ctx.call`) and a `Persist` (→ `kv`); then turns each `StateChanged` of an exposed or companion entity into `update`s. On `Lagged`, it re-reads every exposed entity and sends what differs. On cancellation it calls `shutdown` and returns within 3 s.
  - A later `run` (after a restart by the supervisor) subscribes again and rebuilds.
  - `real.rs` wraps `lar_homekit::server::Server`; E tests it end to end.
- **Tests** (`FakeBridge`, `FakeBackend`, paused time):
  1. Setup declares 2 actions and no entities.
  2. First run makes an identity and saves it in `kv`; a second plugin on the same backend reuses it (same pairing id and code).
  3. Accessories from the §5.8 example and states: the panel (target valid values [0, 1, 3] from `modes` ["home", "away"]), five contact sensors, two leak sensors; names are the friendly names. An exposed `binary_sensor.motion` with `device_class: motion` is skipped, and health names it.
  4. aids: first run gives 2–9 in `expose` order; a restart with the order reversed keeps every aid; adding an entity gives 10; removing one leaves the others' aids.
  5. Updates: front door `on` → (aid, 10, 1); the panel `arming` with `mode` away → current 3, target 1; `armed_away` → 1/1; `pending` → 1/1; `triggered` → 4/1; `disarmed` → 3/3; a panel `unavailable` → `Unreachable`; `sensor.front_door_battery` 15 → Low Battery 1, 25 → 0; `binary_sensor.front_door_tamper` on → Tampered 1 on the door and on the Security System.
  6. A write of target 1 → `ctx.call` of `alarm_control_panel.alarm_arm_away` aimed at the panel with `changed_by: "Apple Home"`; 3 → `alarm_disarm`; 2 when night isn't valid never reaches the plugin (the database refuses it). A call that fails → `update(target)` back to the mapped value.
  7. A pairing reported through `Persist` lands in `kv`; the next run passes it to `start`.
  8. `homekit.status` while unpaired shows `setup_code`; once a pairing exists it doesn't.
  9. `homekit.reset`: `reset` called with a new identity; the old pairings are gone from `kv`; the reply has the new code.
  10. `start` failing with `Listen` → health `Down` naming the port, and `run` returns the error (the supervisor retries).
  11. A `Lagged` receive → every exposed entity re-read; only changed values sent.
  12. Cancellation → `shutdown` called; `run` returns within 3 s.
- **Size:** about 700 lines.

### SV: The accessory server

- **Needs:** PS, PV, HT, AD (and MD for the real responder; its tests run with `mdns: false`). **Owns:** `lar-homekit` `server.rs`, `conn.rs`, `testing.rs` (bodies), `tests/server.rs`.
- **Build:** §5.7, D109, D113.
  - **Listener:** TCP `0.0.0.0:port`; at most 16 connections. Each connection is a task: plain HTTP until pair-verify succeeds, then every byte through a `FramedSession`. Routes: `POST /pair-setup`, `POST /pair-verify`, `GET /accessories`, `GET` and `PUT /characteristics`, `POST /pairings`, `POST /identify`. Anything but pairing and identify before verify → 470.
  - **Pair-setup:** one `SetupServer` for the whole server; a second connection's M1 while one is `in_progress` → Error 7 (Busy). SRP steps run in `spawn_blocking`. A new controller is stored (admin), `Persist::pairings` is called, and the mDNS TXT changes to `sf=0`.
  - **Pairings:** admins only (others get Error 2). Add: store or update (a second add of the same id changes only its admin flag); more than 16 → Error 4. Remove: drop it, close that controller's connections after the reply; removing the last admin removes every pairing, and the server is unpaired (`sf=1`). List: Identifier, PublicKey, Permissions per pairing, separated by 0xFF items.
  - **Events:** each verified connection keeps its subscriptions. `update` stores the value and, if it changed, queues the id for every subscriber; each connection sends one EVENT per 100 ms batch. A `PUT` that changes a value queues it for the others, not for the writer.
  - **Writes:** validate with the database; call the `WriteHandler` (with the controller id); a handler error becomes that item's status; then 204, or 207 with statuses.
  - **Configuration number:** at start, if `saved` has a different layout hash, the number goes up by one (65535 wraps to 1) and `Persist::config_number` is called; with no `saved`, it is 1.
  - **Timeouts:** an unverified connection is closed after `unverified_timeout` without finishing verify; verified connections set TCP keepalive.
  - A bad frame, a bad request or a closed socket ends that connection only.
- **Tests** (real localhost TCP, `testing::Controller`, `mdns: false`, a recording `WriteHandler` and `Persist`):
  1. Unpaired: `Controller::pair` with the code → a pairing (admin) persisted; `status().paired`.
  2. `Controller::verify` then `GET /accessories` → the database's JSON, over the encrypted session.
  3. `GET /accessories` on an unverified connection → 470.
  4. `PUT` target 1 → the handler got `Write { aid: 2, iid: 11, value: Int(1), controller }`; 204. A handler error (−70402) → 207 with that status.
  5. Two verified connections subscribe to (2, 10); `update(2, 10, 1)` → both get one EVENT within 200 ms; a `PUT` by A that changes (2, 11) → B gets an event, A doesn't.
  6. Pair-setup while paired → Error 6. Two connections starting pair-setup at once → the second gets Error 7.
  7. Pairings: the admin adds a user → list shows 2; the user can't add (Error 2); removing the user closes the user's open connection; removing the admin removes all, and the server is unpaired.
  8. A 17th connection is closed at once; an unverified connection with `unverified_timeout` 300 ms is closed after it.
  9. A frame with a changed tag closes that connection; a new connection still works.
  10. `POST /identify` unpaired → 204 and `identify()` called; paired → 400 with status −70401.
  11. Start with a `saved` hash that differs → number 4 from saved 3, and `Persist::config_number` called; the same hash → 3, no call.
  12. `shutdown` closes every connection within 1 s.
- **Size:** about 900 lines. The biggest card; it sits on the critical path, so start it the moment its four inputs are merged.

### The mDNS check (the orchestrator, after MD merges)

Run `mdns_live` once: Lar's responder appears in `dns-sd -B _hap._tcp` next to mDNSResponder, with the right TXT. Silent; no iPhone. If binding 5353 fails on macOS, stop and decide (a fallback is registering through the system's `dns-sd`, which D111 avoids).

### The end-to-end test (was part of E)

- **`tests/homekit_e2e.rs`** (real time, under 30 s): the real binary with `alarm` (sensors that don't exist, so arming works and they are `unavailable`) and `homekit` (`mdns: false`, a free port). `lar homekit code` → `Controller::pair` → `verify` → `GET /accessories` has a Security System with target valid values [0, 1, 3] → subscribe to current state → `PUT` target 1 → `lar alarm` shows `arming` → the EVENT for current state 1 arrives when armed → `lar alarm disarm` → EVENT current 3 → `lar homekit` shows one admin pairing; a restart keeps the pairing (verify works again with the same keys).

---

## 10. L1: Apple Home with a scratch hub (the orchestrator with Jim)

- **Needs:** E merged, the mDNS check passed, L0 done. **About 20 minutes of Jim's time**, with his iPhone. The live service keeps running and isn't touched. Silent: no siren automations in the scratch config.
- **Steps:**
  1. A scratch config in the scratchpad: API on 18124, `homekit` on port 51828 named "Lar Test", `alarm` with the five real door entity names (they don't exist on the scratch hub, so they show as unavailable) and no automations. Start it from Claude's shell (which has Local Network permission).
  2. `dns-sd -B _hap._tcp` lists "Lar Test …".
  3. **Pairing:** Jim opens Home → Add Accessory → More options; "Lar Test" appears; he types the code from `lar homekit code --config <scratch>`; accepts the "uncertified accessory" warning. The Security System appears. **If it doesn't appear:** check the firewall (L0 step 6), then try `advertise_address`.
  4. Arm Home, Arm Away (the exit delay shows as "Arming…"), Disarm from the Home app; `lar alarm` follows each, with `changed_by` "Apple Home".
  5. **Siri:** "Hey Siri, set Security to away", then "disarm Security" (Siri asks to unlock the phone).
  6. **From outside:** Jim turns Wi-Fi off and arms and disarms over cellular (through the HomePod home hub).
  7. Restart the scratch hub: the Home app reconnects within 30 s without re-pairing.
  8. Record what the Home app shows during `arming`, and whether it notifies on `triggered` (`lar alarm trigger --yes` on the scratch hub is silent: no siren automation there).
  9. Clean up: Jim removes "Lar Test" from the Home app; `lar homekit reset --yes`; stop the scratch hub; delete the scratch config. Note anything that surprised us in §16.

---

## Before the cards run (were L0 steps 6 and 7)

- **Network checks (Claude, read-only):** `/usr/libexec/ApplicationFirewall/socketfilterfw --getglobalstate` (if the firewall is on, Lar.app may need "Allow incoming connections", wave 5 step 6); `lsof -nP -iTCP:51827 -iTCP:51828` (free); `lsof -nP -iUDP:5353` (mDNSResponder holds it, which D111 expects). **Jim:** opens `http://<the Mac's IP>:8124/ui/` on his iPhone over Wi-Fi, so we know the phone reaches Lar at all.
- **Apple Home (Jim):** in Home Settings → Home Hubs & Bridges, a HomePod shows as connected (needed for arming from outside the house). If HA's old bridge ("HASS Bridge" or similar) is still listed with "No Response" tiles, Jim removes it, so Siri doesn't find two security systems.

## Risks

| Risk | Mitigation |
|---|---|
| macOS won't let Lar share UDP 5353, or the firewall blocks incoming HomeKit connections | The silent mDNS check right after MD; L0 step 6 reads the firewall state; L1 tests a real pairing before going live; `advertise_address` for a wrong address; the web UI and CLI work without HomeKit |
| A pairing detail differs from Apple's (signature layout, HKDF strings, TLV order) | Each card cites the spec; HKDF fixtures from an independent script; RFC 8032 vectors; L1 pairs a real iPhone before the live service changes |
| Someone pairs with the bridge | Pair-setup is refused once paired; the code is random, shown only while unpaired, never logged; 100 failures lock it; `lar.db` is 0600 |
| The HomeKit identity is lost (deleted `lar.db`) | Jim removes the bridge from the Home app and pairs again (2 minutes); rooms must be set again; `docs/homekit.md` says so |

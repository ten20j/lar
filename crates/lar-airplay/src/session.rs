//! One whole session with a speaker (open, play, tear down) and the self-test. Card SE writes the bodies.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use lar_hap::Key32;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};

use crate::audio::Clip;
use crate::conn::{ConnTiming, Connection};
use crate::{AirPlayError, Command, PlayEnd, PlayOptions, Random, SenderIdentity, Target, plist};

/// Timings tests can shorten. Default: the values in consts.rs and §2.2.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionTiming {
    /// Connection timeouts.
    pub conn: ConnTiming,
    /// How often POST /feedback goes out: 2 s.
    pub feedback_every: Duration,
    /// How often a sync packet goes out: 1 s.
    pub sync_every: Duration,
    /// Missed feedbacks in a row that end the session: 3.
    pub feedback_misses: u32,
    /// How often to try the event channel's connection: 5.
    pub event_connect_tries: u32,
    /// The wait between those tries: 1 s.
    pub event_retry: Duration,
}

impl Default for SessionTiming {
    fn default() -> Self {
        Self {
            conn: ConnTiming::default(),
            feedback_every: Duration::from_secs(2),
            sync_every: Duration::from_secs(1),
            feedback_misses: 3,
            event_connect_tries: 5,
            event_retry: Duration::from_secs(1),
        }
    }
}

/// Who we are, where randomness comes from, and the timings.
#[derive(Clone)] // Debug omits rng
pub struct SessionConfig {
    /// What the speaker is told in SETUP.
    pub identity: SenderIdentity,
    /// The source of random bytes.
    pub rng: Arc<dyn Random>,
    /// The timings.
    pub timing: SessionTiming,
}

impl fmt::Debug for SessionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionConfig")
            .field("identity", &self.identity)
            .field("timing", &self.timing)
            .finish_non_exhaustive()
    }
}

/// An open, paired session that has done both SETUPs and is ready to play.
#[allow(dead_code)] // the fields are read by the bodies of card SE
pub struct Session {
    conn: Connection,
    info: plist::Value,
    audio: UdpSocket,
    control: UdpSocket,
    timing: UdpSocket,
    initial_volume: Option<f32>,
    stream_key: Key32,
    event_task: Option<tokio::task::JoinHandle<()>>,
    cfg: SessionConfig,
}

impl Session {
    /// Connect, plain GET /info, pair, first SETUP, event channel, second SETUP (§2.2 steps 2–7).
    pub async fn open(target: &Target, cfg: &SessionConfig) -> Result<Session, AirPlayError> {
        let _ = (target, cfg);
        todo!("card SE")
    }

    /// §2.2 steps 8–12. Sends on `started` after the first audio packet is out. Plays until the clip ends,
    /// a Stop arrives or an error. Always restores the initial volume (D87) and sends FLUSH and TEARDOWN,
    /// within STOP_TIMEOUT. Three missed feedbacks in a row, or the TCP connection closing, end it with an error.
    pub async fn play(
        self,
        clip: Clip,
        opts: PlayOptions,
        commands: mpsc::Receiver<Command>,
        started: oneshot::Sender<()>,
    ) -> Result<PlayEnd, AirPlayError> {
        let _ = (clip, opts, commands, started);
        todo!("card SE")
    }

    /// The speaker's GET /info.
    pub fn info(&self) -> &plist::Value {
        &self.info
    }
}

/// What a self-test measured.
#[derive(Clone, Debug, PartialEq)]
pub struct SelfTestReport {
    /// The speaker's name.
    pub name: String,
    /// Its model, from /info.
    pub model: Option<String>,
    /// Its source version, from /info.
    pub source_version: Option<String>,
    /// Milliseconds to connect.
    pub connect_ms: u32,
    /// Milliseconds to pair.
    pub pair_ms: u32,
    /// Milliseconds to start streaming (deep test only).
    pub stream_ms: Option<u32>,
}

/// Light: connect, GET /info, pair, encrypted GET /info, close. Deep: a whole session that plays 1 s of
/// silence at volume 0.0 (D89).
pub async fn self_test(
    target: &Target,
    cfg: &SessionConfig,
    deep: bool,
) -> Result<SelfTestReport, AirPlayError> {
    let _ = (target, cfg, deep);
    todo!("card SE")
}

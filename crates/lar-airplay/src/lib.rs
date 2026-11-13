//! A native AirPlay 2 audio sender: discovery, transient HomeKit pairing, RTSP, and encrypted RTP.
//!
//! Neither this crate nor `lar-hap` depends on `serde`. See `phase-6-plan.md` for the design.

use std::net::SocketAddr;
use std::time::Duration;

pub mod audio;
pub mod conn;
pub mod consts;
pub mod discovery;
pub mod player;
pub mod plist;
pub mod rtp;
pub mod rtsp;
pub mod session;
pub mod stream;
#[doc(hidden)]
pub mod testing;

pub use lar_hap::{Random, SystemRandom};

/// Everything that can go wrong while talking to a speaker.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum AirPlayError {
    /// The speaker did not answer the connection.
    #[error("can't reach {0}")]
    Unreachable(String),
    /// The speaker said no to pairing.
    #[error(
        "the speaker refused pairing ({0}); in the Home app, check that \"Allow Speaker & TV Access\" lets everyone on this network play"
    )]
    PairingRefused(String),
    /// Pairing failed for another reason.
    #[error("pairing failed: {0}")]
    Pairing(String),
    /// The speaker is serving someone else (RTSP 453).
    #[error("the speaker is busy")]
    Busy,
    /// A request got a non-success status.
    #[error("the speaker answered {status} to {method}")]
    Status {
        /// The request method.
        method: String,
        /// The status code.
        status: u16,
    },
    /// Something the speaker should have sent did not arrive in time.
    #[error("timed out waiting for {0}")]
    Timeout(String),
    /// The connection closed.
    #[error("the connection closed")]
    Closed,
    /// The speaker sent something this sender does not understand.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The speaker lacks a feature this sender needs.
    #[error("this speaker can't be used: {0}")]
    Unsupported(String),
    /// The clip can't be used.
    #[error("clip: {0}")]
    Clip(String),
    /// An operating-system error.
    #[error("{0}")]
    Io(String),
    /// The player is stopping.
    #[error("shutting down")]
    ShuttingDown,
}

/// One speaker to play to, already resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The speaker's name, as shown to users.
    pub name: String,
    /// Where its AirPlay port listens.
    pub addr: SocketAddr,
}

/// How often a clip plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    /// One time.
    Once,
    /// This many times in a row.
    Times(u32),
    /// Until stopped.
    Forever,
}

/// What to do when playing.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayOptions {
    /// 0.0–1.0 (D87); None keeps the speaker's current volume.
    pub volume: Option<f32>,
    /// How often the clip plays.
    pub repeat: Repeat,
    /// Enforced by `Player` across reconnects; `Session::play` ignores it.
    pub max_duration: Option<Duration>,
}

/// Sent to a playing session.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Change the volume (0.0–1.0).
    SetVolume(f32),
    /// End the play.
    Stop,
}

/// How a play ended without an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayEnd {
    /// The clip played to its end.
    Finished,
    /// Someone sent Stop.
    Stopped,
    /// The longest allowed duration passed.
    TimedOut,
}

/// Who Lar says it is in SETUP (D90).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderIdentity {
    /// A locally administered MAC-style id, "02:xx:xx:xx:xx:xx".
    pub device_id: String,
    /// The name shown on the speaker.
    pub name: String,
}

impl SenderIdentity {
    /// A new random identity: the "02" prefix marks a locally administered address.
    pub fn random(rng: &dyn Random) -> Self {
        let mut bytes = [0u8; 5];
        rng.fill(&mut bytes);
        let device_id = format!(
            "02:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4]
        );
        Self {
            device_id,
            name: "Lar".to_string(),
        }
    }
}

/// 0.0–1.0 → dB (pyatv protocols/airplay/utils.py, pct_to_dbfs): linear onto −30…0, and 0.0 → −144.
pub fn volume_to_db(volume: f32) -> f32 {
    // NaN must never reach the speaker as a level, so it counts as mute.
    if volume.is_nan() || volume <= 0.0 {
        return consts::DB_MUTE;
    }
    consts::DB_MIN + volume.min(1.0) * (consts::DB_MAX - consts::DB_MIN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lar_hap::FixedRandom;

    #[test]
    fn volume_maps_onto_decibels() {
        assert_eq!(volume_to_db(0.0), -144.0);
        assert_eq!(volume_to_db(0.5), -15.0);
        assert_eq!(volume_to_db(1.0), 0.0);
        assert_eq!(volume_to_db(0.25), -22.5);
    }

    #[test]
    fn volume_out_of_range_is_clamped() {
        assert_eq!(volume_to_db(-1.0), -144.0);
        assert_eq!(volume_to_db(f32::NAN), -144.0);
        assert_eq!(volume_to_db(2.0), 0.0);
    }

    #[test]
    fn sender_identity_is_locally_administered() {
        let id = SenderIdentity::random(&FixedRandom::new(0x10));
        assert_eq!(id.device_id.len(), 17);
        assert!(id.device_id.starts_with("02:"));
        assert_eq!(id.device_id, "02:10:11:12:13:14");
        assert_eq!(id.name, "Lar");
    }
}

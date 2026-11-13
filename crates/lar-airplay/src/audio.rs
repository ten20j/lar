//! Clips (WAV files, tones) and the packetizer that cuts them into 352-frame packets.
//! Card AU writes the bodies.

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::Repeat;

/// Interleaved 16-bit samples. Clones share the samples. Debug shows frames and channels only.
#[derive(Clone, PartialEq)]
pub struct Clip {
    channels: u16,
    samples: Arc<[i16]>,
}

impl fmt::Debug for Clip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let frames = self.samples.len() / usize::from(self.channels.max(1));
        write!(f, "Clip({frames} frames, {} channels)", self.channels)
    }
}

impl Clip {
    /// Reads a WAV file already in memory.
    pub fn from_wav(bytes: &[u8]) -> Result<Clip, ClipError> {
        let _ = bytes;
        todo!("card AU")
    }

    /// Blocking file read: call it inside spawn_blocking.
    pub fn load(path: &Path) -> Result<Clip, ClipError> {
        let _ = path;
        todo!("card AU")
    }

    /// Stereo sine at −12 dBFS with 5 ms fades at both ends.
    pub fn tone(hz: u32, ms: u32) -> Clip {
        let _ = (hz, ms);
        todo!("card AU")
    }

    /// Stereo silence.
    pub fn silence(ms: u32) -> Clip {
        let _ = ms;
        todo!("card AU")
    }

    /// The number of frames (one sample per channel).
    pub fn frames(&self) -> u64 {
        todo!("card AU")
    }

    /// The number of channels.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// The playing time.
    pub fn duration(&self) -> Duration {
        todo!("card AU")
    }
}

/// Why a clip could not be used.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum ClipError {
    /// The file could not be read.
    #[error("can't read {0}")]
    Io(String),
    /// The bytes are not a WAV file.
    #[error("not a WAV file")]
    NotWav,
    /// Names what is wrong and gives the afconvert and ffmpeg commands that fix it.
    #[error("{0}")]
    Unsupported(String),
    /// Longer than the limit.
    #[error("the clip is {0} s long; the limit is 120 s")]
    TooLong(u32),
    /// No samples.
    #[error("the clip has no audio")]
    Empty,
}

/// Turns a clip and a repeat into 352-frame packets of stereo PCM in the wire's byte order.
/// Packet n is a pure function of n, so a retransmit can rebuild it (D91).
pub struct Packetizer {
    #[allow(dead_code)] // read by the bodies of card AU
    clip: Clip,
    #[allow(dead_code)] // read by the bodies of card AU
    repeat: Repeat,
}

impl Packetizer {
    /// A packetizer for `clip` played `repeat` times.
    pub fn new(clip: Clip, repeat: Repeat) -> Self {
        Self { clip, repeat }
    }

    /// Packet n's 1,408 bytes, or None past the end. Repeats run on without a gap; the very last packet is zero-padded.
    pub fn payload(&self, n: u64) -> Option<[u8; 1408]> {
        let _ = n;
        todo!("card AU")
    }

    /// The number of packets; None for Forever.
    pub fn packets(&self) -> Option<u64> {
        todo!("card AU")
    }
}

//! Clips (WAV files, tones) and the packetizer that cuts them into 352-frame packets.
//!
//! Facts used here, and where they come from:
//! - pyatv `protocols/raop/audio_source.py`, `_to_audio_samples`: the 16-bit samples are
//!   byte-swapped on a little-endian host, so the wire carries big-endian samples
//!   (`consts::PCM_BIG_ENDIAN`; the real speaker confirms it in card L1).
//! - pyatv `audio_source.py`, `FRAMES_PER_PACKET = 352`: one packet holds 352 stereo frames.
//! - RIFF/WAVE (Microsoft's format notes): chunks are a 4-byte id and a little-endian 4-byte
//!   size, followed by the body and one pad byte when the size is odd. `WAVE_FORMAT_EXTENSIBLE`
//!   (0xFFFE) carries the real format as the first two bytes of a 16-byte sub-format GUID.
//! - Apple's `afconvert` adds an `FLLR` padding chunk before `data`, so unknown chunks are skipped.

use std::fmt;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::Repeat;
use crate::consts::{FRAMES_PER_PACKET, MAX_CLIP_SECS, PCM_BIG_ENDIAN};

/// The only sample rate the speakers get (D83).
const SAMPLE_RATE: u32 = 44_100;
/// Largest file `Clip::load` reads. A 120 s stereo clip is 21 MB, so this leaves room for
/// header chunks while a huge file cannot fill the memory.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// The PCM sub-format GUID of WAVE_FORMAT_EXTENSIBLE (KSDATAFORMAT_SUBTYPE_PCM).
const PCM_GUID: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
/// The bytes of one packet: 352 stereo frames of 16-bit samples.
const PACKET_BYTES: usize = FRAMES_PER_PACKET as usize * 4;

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

/// Builds the `Unsupported` text: what is wrong, then the two commands that fix it.
fn unsupported(problem: &str) -> ClipError {
    ClipError::Unsupported(format!(
        "{problem}. Lar plays 16-bit WAV files at 44,100 Hz, mono or stereo. Convert the file with \
         `afconvert -f WAVE -d LEI16@44100 -c 2 in.mp3 out.wav` (macOS) or \
         `ffmpeg -i in.mp3 -ar 44100 -ac 2 -sample_fmt s16 out.wav` (Linux)"
    ))
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

impl Clip {
    /// Reads a WAV file already in memory.
    pub fn from_wav(bytes: &[u8]) -> Result<Clip, ClipError> {
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(ClipError::NotWav);
        }
        let mut fmt_body: Option<&[u8]> = None;
        let mut data: Option<&[u8]> = None;
        let mut pos = 12usize;
        // Walk the chunks. Every other chunk (FLLR, LIST, ...) is skipped.
        while let Some(head) = bytes.get(pos..pos.saturating_add(8)) {
            let size = le_u32(head, 4).unwrap_or(0) as usize;
            let start = pos + 8;
            // A chunk that claims more than the file has is cut at the end of the file.
            let end = start.saturating_add(size).min(bytes.len());
            let body = &bytes[start.min(bytes.len())..end];
            match &head[0..4] {
                b"fmt " if fmt_body.is_none() => fmt_body = Some(body),
                b"data" if data.is_none() => data = Some(body),
                _ => {}
            }
            if fmt_body.is_some() && data.is_some() {
                break;
            }
            // The pad byte after an odd-sized chunk is not counted in its size.
            pos = start.saturating_add(size).saturating_add(size & 1);
        }
        let fmt_body = fmt_body.ok_or(ClipError::NotWav)?;
        if fmt_body.len() < 16 {
            return Err(ClipError::NotWav);
        }
        let mut tag = le_u16(fmt_body, 0).unwrap_or(0);
        let channels = le_u16(fmt_body, 2).unwrap_or(0);
        let rate = le_u32(fmt_body, 4).unwrap_or(0);
        let bits = le_u16(fmt_body, 14).unwrap_or(0);
        if tag == 0xFFFE {
            // cbSize (2 bytes at 16), valid bits, channel mask, then the 16-byte GUID at 24.
            match fmt_body.get(24..40) {
                Some(guid) if guid == PCM_GUID => tag = 1,
                Some(guid) if guid[2..] == PCM_GUID[2..] => {
                    tag = le_u16(guid, 0).unwrap_or(0);
                }
                _ => return Err(unsupported("the WAV extensible format is damaged")),
            }
        }
        match tag {
            1 => {}
            3 => {
                return Err(unsupported(&format!(
                    "the WAV file holds {bits}-bit floating-point samples"
                )));
            }
            other => {
                return Err(unsupported(&format!(
                    "the WAV file uses audio format {other}, not plain PCM"
                )));
            }
        }
        if bits != 16 {
            return Err(unsupported(&format!("the WAV file has {bits}-bit samples")));
        }
        if channels != 1 && channels != 2 {
            return Err(unsupported(&format!(
                "the WAV file has {channels} channels"
            )));
        }
        if rate != SAMPLE_RATE {
            return Err(unsupported(&format!(
                "the WAV file has a sample rate of {rate} Hz"
            )));
        }
        let data = data.ok_or(ClipError::Empty)?;
        // Whole frames only, so a cut-off file still plays what it has.
        let frame_bytes = 2 * usize::from(channels);
        let frames = data.len() / frame_bytes;
        if frames == 0 {
            return Err(ClipError::Empty);
        }
        if frames as u64 > u64::from(MAX_CLIP_SECS) * u64::from(SAMPLE_RATE) {
            let secs = (frames as u64).div_ceil(u64::from(SAMPLE_RATE));
            return Err(ClipError::TooLong(u32::try_from(secs).unwrap_or(u32::MAX)));
        }
        let samples: Vec<i16> = data[..frames * frame_bytes]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        Ok(Clip {
            channels,
            samples: samples.into(),
        })
    }

    /// Blocking file read: call it inside spawn_blocking.
    pub fn load(path: &Path) -> Result<Clip, ClipError> {
        let io = |e: std::io::Error| ClipError::Io(format!("{}: {e}", path.display()));
        let file = std::fs::File::open(path).map_err(io)?;
        let mut bytes = Vec::new();
        // The cap keeps a huge file out of memory; such a file is far over 120 s anyway.
        file.take(MAX_FILE_BYTES)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        Clip::from_wav(&bytes)
    }

    /// Stereo sine at −12 dBFS with 5 ms fades at both ends.
    pub fn tone(hz: u32, ms: u32) -> Clip {
        let frames = u64::from(SAMPLE_RATE) * u64::from(ms) / 1000;
        let fade = (u64::from(SAMPLE_RATE) * 5 / 1000).min(frames / 2);
        // −12 dBFS = 10^(−12/20) of full scale.
        let peak = 10f64.powf(-12.0 / 20.0) * f64::from(i16::MAX);
        let step = 2.0 * std::f64::consts::PI * f64::from(hz) / f64::from(SAMPLE_RATE);
        let mut samples = Vec::with_capacity(frames as usize * 2);
        for n in 0..frames {
            let ramp = if n < fade {
                n as f64 / fade as f64
            } else if frames - 1 - n < fade {
                (frames - 1 - n) as f64 / fade as f64
            } else {
                1.0
            };
            // Rounded and inside i16 range because peak < i16::MAX.
            let v = (peak * ramp * (step * n as f64).sin()).round() as i16;
            samples.push(v);
            samples.push(v);
        }
        Clip {
            channels: 2,
            samples: samples.into(),
        }
    }

    /// Stereo silence.
    pub fn silence(ms: u32) -> Clip {
        let frames = u64::from(SAMPLE_RATE) * u64::from(ms) / 1000;
        Clip {
            channels: 2,
            samples: vec![0i16; frames as usize * 2].into(),
        }
    }

    /// The number of frames (one sample per channel).
    pub fn frames(&self) -> u64 {
        (self.samples.len() / usize::from(self.channels.max(1))) as u64
    }

    /// The number of channels.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// The playing time.
    pub fn duration(&self) -> Duration {
        Duration::from_nanos(self.frames() * 1_000_000_000 / u64::from(SAMPLE_RATE))
    }

    /// True when both clips point at the same sample buffer. For tests of the sharing promise.
    #[doc(hidden)]
    pub fn shares_samples_with(&self, other: &Clip) -> bool {
        Arc::ptr_eq(&self.samples, &other.samples)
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
    clip: Clip,
    repeat: Repeat,
}

impl Packetizer {
    /// A packetizer for `clip` played `repeat` times.
    pub fn new(clip: Clip, repeat: Repeat) -> Self {
        Self { clip, repeat }
    }

    /// The frames in the whole play; None for Forever. `Times(0)` plays nothing.
    fn total_frames(&self) -> Option<u64> {
        match self.repeat {
            Repeat::Once => Some(self.clip.frames()),
            Repeat::Times(k) => Some(self.clip.frames() * u64::from(k)),
            Repeat::Forever => None,
        }
    }

    /// Packet n's 1,408 bytes, or None past the end. Repeats run on without a gap; the very last packet is zero-padded.
    pub fn payload(&self, n: u64) -> Option<[u8; 1408]> {
        let clip_frames = self.clip.frames();
        if clip_frames == 0 {
            return None;
        }
        let first = n.checked_mul(u64::from(FRAMES_PER_PACKET))?;
        let total = self.total_frames();
        if total.is_some_and(|t| first >= t) {
            return None;
        }
        let ch = usize::from(self.clip.channels);
        let mut out = [0u8; PACKET_BYTES];
        for i in 0..u64::from(FRAMES_PER_PACKET) {
            let g = first.checked_add(i)?;
            if total.is_some_and(|t| g >= t) {
                break; // the rest stays zero
            }
            // The clip loops by taking the position modulo its length: no gap at the seam.
            let at = (g % clip_frames) as usize * ch;
            let left = self.clip.samples[at];
            let right = if ch == 2 {
                self.clip.samples[at + 1]
            } else {
                left
            };
            let o = i as usize * 4;
            let (l, r) = if PCM_BIG_ENDIAN {
                (left.to_be_bytes(), right.to_be_bytes())
            } else {
                (left.to_le_bytes(), right.to_le_bytes())
            };
            out[o..o + 2].copy_from_slice(&l);
            out[o + 2..o + 4].copy_from_slice(&r);
        }
        Some(out)
    }

    /// The number of packets; None for Forever.
    pub fn packets(&self) -> Option<u64> {
        self.total_frames()
            .map(|t| t.div_ceil(u64::from(FRAMES_PER_PACKET)))
    }
}

//! Every wire constant and limit of the AirPlay sender. Each cites its source.
//! "pyatv" is `https://github.com/postlund/pyatv` at commit `b277a4c8222e` (paths are under `pyatv/`).

use std::time::Duration;

/// The User-Agent of AirPlay requests (pyatv support/rtsp.py).
pub const USER_AGENT: &str = "AirPlay/550.10";
/// The User-Agent during pair-setup (pyatv protocols/airplay/auth/hap_transient.py).
pub const PAIR_USER_AGENT: &str = "AirPlay/320.20";
/// The X-Apple-HKP value for transient pairing (pyatv protocols/airplay/auth/hap_transient.py).
pub const HKP_TRANSIENT: &str = "4";
/// HKDF salt of the control channel (pyatv protocols/airplay/auth/__init__.py).
pub const CONTROL_SALT: &str = "Control-Salt";
/// HKDF info for what the sender writes on the control channel (ibid.).
pub const CONTROL_WRITE: &str = "Control-Write-Encryption-Key";
/// HKDF info for what the sender reads on the control channel (ibid.).
pub const CONTROL_READ: &str = "Control-Read-Encryption-Key";
/// HKDF salt of the event channel (pyatv protocols/raop/protocols/airplayv2.py).
pub const EVENTS_SALT: &str = "Events-Salt";
/// HKDF info for the event channel's write key (ibid.).
pub const EVENTS_WRITE: &str = "Events-Write-Encryption-Key";
/// HKDF info for the event channel's read key (ibid.).
pub const EVENTS_READ: &str = "Events-Read-Encryption-Key";
/// The Content-Type of binary property lists.
pub const BPLIST_TYPE: &str = "application/x-apple-binary-plist";
/// SETUP `type` of a real-time audio stream (airplayv2.py, setup_audio_stream).
pub const STREAM_TYPE_REALTIME: i64 = 96;
/// SETUP `ct` for uncompressed PCM (airplayv2.py, setup_audio_stream).
pub const COMPRESSION_PCM: i64 = 1;
/// SETUP `audioFormat` for 44,100 Hz, 16-bit, 2-channel PCM (airplayv2.py).
pub const AUDIO_FORMAT_PCM_44100_16_2: i64 = 0x800;
/// Samples per second.
pub const SAMPLE_RATE: u32 = 44_100;
/// Frames in one RTP audio packet (pyatv support/rtsp.py).
pub const FRAMES_PER_PACKET: u32 = 352;
/// Payload bytes of one packet: 352 frames x 2 channels x 2 bytes.
pub const BYTES_PER_PACKET: usize = 1_408;
/// Whether samples go on the wire big-endian (pyatv audio_source.py, _to_audio_samples); L1 confirms by ear.
pub const PCM_BIG_ENDIAN: bool = true;
/// The playout latency in frames, 1.5 s (pyatv protocols/raop/protocols/__init__.py, StreamContext).
pub const LATENCY_FRAMES: u32 = 66_150;
/// The smallest latency the speaker accepts, in frames (airplayv2.py).
pub const LATENCY_MIN: i64 = 11_025;
/// The largest latency the speaker accepts, in frames (airplayv2.py).
pub const LATENCY_MAX: i64 = 88_200;
/// The most audio packets sent in one burst when catching up (D91).
pub const MAX_BURST: usize = 32;
/// The usual AirPlay port.
pub const DEFAULT_PORT: u16 = 7000;
/// The DNS-SD service to browse.
pub const MDNS_SERVICE: &str = "_airplay._tcp.local";
/// The longest clip, in seconds (D83).
pub const MAX_CLIP_SECS: u32 = 120;
/// The quietest volume that isn't mute, in dB (pyatv protocols/airplay/utils.py).
pub const DB_MIN: f32 = -30.0;
/// The loudest volume, in dB (ibid.).
pub const DB_MAX: f32 = 0.0;
/// Mute, in dB (ibid.).
pub const DB_MUTE: f32 = -144.0;
/// How long a play may take to start (D85).
pub const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a stop may take (D88).
pub const STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// How many times a busy speaker is tried (D86).
pub const BUSY_TRIES: u32 = 3;
/// The longest wait between reconnects (D86).
pub const RECONNECT_MAX: Duration = Duration::from_secs(30);

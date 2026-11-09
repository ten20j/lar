//! The raw-reading block format v1 (Phase 3 plan section 5.4, D30). Card CO fills this in.
// CARD CO: delete this line once the bodies are in.
#![allow(unused_variables)]

/// A numeric state as stored: an exact decimal, a float that isn't one, or a gap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sample {
    /// `mantissa / 10^scale`, exactly.
    Dec {
        /// The digits without the point.
        mantissa: i64,
        /// How many digits were after the point (at most 9).
        scale: u8,
    },
    /// A finite float that doesn't fit `Dec`.
    Float(f64),
    /// No usable number.
    Gap,
}

impl Sample {
    /// `^-?[0-9]+(\.[0-9]+)?$` with at most 9 decimals and |mantissa| < 2^53 → Dec;
    /// else any finite `str::parse::<f64>` → Float; else Gap ("unavailable", "inf", "NaN", "").
    pub fn parse(state: &str) -> Sample {
        todo!("card CO")
    }

    /// Dec → mantissa as f64 / 10^scale (exact division, so equal to parsing the string); Gap → None.
    pub fn value(&self) -> Option<f64> {
        todo!("card CO")
    }
}

/// Why a block could not be written or read.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CodecError {
    /// The block's version byte is not 1.
    #[error("unknown block version {0}")]
    Version(u8),
    /// The scale byte is above 9.
    #[error("bad scale {0}")]
    Scale(u8),
    /// The block ends early.
    #[error("block is truncated")]
    Truncated,
    /// Bytes remain after the last point.
    #[error("block has trailing bytes")]
    Trailing,
    /// Points are not sorted by time.
    #[error("points are not sorted by time")]
    Unsorted,
    /// A point's time is outside the block's hour.
    #[error("time {0} is outside the block's hour")]
    OutsideHour(i64),
    /// An unknown kind byte after a special marker.
    #[error("unknown point kind {0}")]
    Kind(u8),
    /// The point count disagrees with the data.
    #[error("point count does not match the data")]
    Count,
}

/// Writes one hour's points as a block.
pub fn encode(hour: i64, points: &[(i64, Sample)]) -> Result<Vec<u8>, CodecError> {
    todo!("card CO")
}

/// Reads a block back; every decimal comes back with the block's scale.
pub fn decode(hour: i64, bytes: &[u8]) -> Result<Vec<(i64, Sample)>, CodecError> {
    todo!("card CO")
}

/// Sorted by time (stable: `existing` first at equal times), dropping a point equal in time and value to the one before it.
pub fn merge(existing: Vec<(i64, Sample)>, staged: Vec<(i64, Sample)>) -> Vec<(i64, Sample)> {
    todo!("card CO")
}

/// Unsigned LEB128.
#[allow(clippy::ptr_arg)] // the real body pushes to the Vec; card CO removes this
pub fn write_varint(out: &mut Vec<u8>, v: u64) {
    todo!("card CO")
}

/// Reads an unsigned LEB128 at `*pos` and advances it.
pub fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<u64, CodecError> {
    todo!("card CO")
}

/// Maps signed to unsigned so small magnitudes stay small.
pub fn zigzag(v: i64) -> u64 {
    todo!("card CO")
}

/// The inverse of [`zigzag`].
pub fn unzigzag(v: u64) -> i64 {
    todo!("card CO")
}

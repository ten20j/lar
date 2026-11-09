//! The raw-reading block format v1 (Phase 3 plan section 5.4, D30). Card CO fills this in.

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
        let bytes = state.as_bytes();
        let (neg, digits) = match bytes.first() {
            Some(b'-') => (true, &bytes[1..]),
            _ => (false, bytes),
        };
        let (int_part, frac_part) = match digits.iter().position(|&b| b == b'.') {
            Some(i) => (&digits[..i], Some(&digits[i + 1..])),
            None => (digits, None),
        };
        let all_digits = |d: &[u8]| !d.is_empty() && d.iter().all(u8::is_ascii_digit);
        let shaped = all_digits(int_part) && frac_part.is_none_or(all_digits);
        if shaped {
            let frac = frac_part.unwrap_or(&[]);
            if frac.len() <= 9 {
                // Digits go straight into an integer, never through f64; overflow falls to Float.
                let mut m: i64 = 0;
                let mut ok = true;
                for &d in int_part.iter().chain(frac) {
                    match m
                        .checked_mul(10)
                        .and_then(|v| v.checked_add(i64::from(d - b'0')))
                    {
                        Some(v) if v < MAX_MANTISSA => m = v,
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok && neg && m == 0 {
                    // Dec has no negative zero; the float escape keeps the sign bit.
                    return Sample::Float(-0.0);
                }
                if ok {
                    return Sample::Dec {
                        mantissa: if neg { -m } else { m },
                        scale: frac.len() as u8, // at most 9
                    };
                }
            }
        }
        match state.parse::<f64>() {
            Ok(f) if f.is_finite() => Sample::Float(f),
            _ => Sample::Gap,
        }
    }

    /// Dec → mantissa as f64 / 10^scale (exact division, so equal to parsing the string); Gap → None.
    pub fn value(&self) -> Option<f64> {
        match *self {
            Sample::Dec { mantissa, scale } => Some(mantissa as f64 / pow10(scale)),
            Sample::Float(f) => Some(f),
            Sample::Gap => None,
        }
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
    let start = hour_start(hour, 0)?;
    let mut p: u8 = 0;
    for (_, s) in points {
        if let Sample::Dec { scale, .. } = s {
            if *scale > 9 {
                return Err(CodecError::Scale(*scale));
            }
            p = p.max(*scale);
        }
    }
    let mut out = Vec::with_capacity(points.len() * 4 + 8);
    out.push(1);
    out.push(p);
    write_varint(&mut out, points.len() as u64);
    let mut prev_t = start;
    let mut prev_m: i64 = 0;
    for &(t, s) in points {
        if t < prev_t {
            // Before the previous point, or (for the first) before the hour.
            return Err(if t < start {
                CodecError::OutsideHour(t)
            } else {
                CodecError::Unsorted
            });
        }
        if t >= start + MS_PER_HOUR {
            return Err(CodecError::OutsideHour(t));
        }
        let dt = (t - prev_t) as u64;
        prev_t = t;
        let rescaled = match s {
            Sample::Dec { mantissa, scale } => mantissa
                .checked_mul(10i64.pow(u32::from(p - scale)))
                .filter(|m| m.unsigned_abs() < MAX_MANTISSA as u64),
            _ => None,
        };
        match (s, rescaled) {
            (Sample::Dec { .. }, Some(m)) => {
                write_varint(&mut out, dt << 1);
                write_varint(&mut out, zigzag(m.wrapping_sub(prev_m)));
                prev_m = m;
            }
            (Sample::Gap, _) => {
                write_varint(&mut out, (dt << 1) | 1);
                out.push(0);
            }
            (other, _) => {
                // A float, or a decimal too big to rescale: stored exactly as its f64 value.
                let f = other.value().unwrap_or(0.0);
                write_varint(&mut out, (dt << 1) | 1);
                out.push(1);
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
    }
    Ok(out)
}

/// Reads a block back; every decimal comes back with the block's scale.
pub fn decode(hour: i64, bytes: &[u8]) -> Result<Vec<(i64, Sample)>, CodecError> {
    let start = hour_start(hour, 0)?;
    let mut pos = 0usize;
    let version = *bytes.first().ok_or(CodecError::Truncated)?;
    if version != 1 {
        return Err(CodecError::Version(version));
    }
    let scale = *bytes.get(1).ok_or(CodecError::Truncated)?;
    if scale > 9 {
        return Err(CodecError::Scale(scale));
    }
    pos += 2;
    let count = read_varint(bytes, &mut pos)?;
    // Every point takes at least two bytes, so the allocation is bounded by the input.
    let mut out = Vec::with_capacity((count as usize).min(bytes.len() / 2));
    let mut t = start;
    let mut m: i64 = 0;
    for _ in 0..count {
        if pos >= bytes.len() {
            return Err(CodecError::Count);
        }
        let head = read_varint(bytes, &mut pos)?;
        let dt = i64::try_from(head >> 1).map_err(|_| CodecError::Count)?;
        t = t.checked_add(dt).ok_or(CodecError::Count)?;
        if t >= start + MS_PER_HOUR {
            return Err(CodecError::OutsideHour(t));
        }
        if head & 1 == 0 {
            let d = unzigzag(read_varint(bytes, &mut pos)?);
            m = m.checked_add(d).ok_or(CodecError::Count)?;
            out.push((t, Sample::Dec { mantissa: m, scale }));
        } else {
            let kind = *bytes.get(pos).ok_or(CodecError::Truncated)?;
            pos += 1;
            match kind {
                0 => out.push((t, Sample::Gap)),
                1 => {
                    let raw = bytes.get(pos..pos + 8).ok_or(CodecError::Truncated)?;
                    pos += 8;
                    let mut a = [0u8; 8];
                    a.copy_from_slice(raw);
                    out.push((t, Sample::Float(f64::from_le_bytes(a))));
                }
                k => return Err(CodecError::Kind(k)),
            }
        }
    }
    if pos != bytes.len() {
        return Err(CodecError::Trailing);
    }
    Ok(out)
}

/// Sorted by time (stable: `existing` first at equal times), dropping a point equal in time and value to the one before it.
pub fn merge(existing: Vec<(i64, Sample)>, staged: Vec<(i64, Sample)>) -> Vec<(i64, Sample)> {
    let mut all = existing;
    all.extend(staged);
    // Stable, so `existing` stays first at equal times.
    all.sort_by_key(|p| p.0);
    let mut out: Vec<(i64, Sample)> = Vec::with_capacity(all.len());
    for p in all {
        if let Some(last) = out.last()
            && last.0 == p.0
            && same_value(&last.1, &p.1)
        {
            continue;
        }
        out.push(p);
    }
    out
}

/// Unsigned LEB128.
pub fn write_varint(out: &mut Vec<u8>, v: u64) {
    let mut v = v;
    while v >= 0x80 {
        out.push((v as u8 & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Reads an unsigned LEB128 at `*pos` and advances it.
pub fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<u64, CodecError> {
    let mut v: u64 = 0;
    for i in 0..10 {
        let b = *bytes.get(*pos).ok_or(CodecError::Truncated)?;
        *pos += 1;
        let low = u64::from(b & 0x7F);
        if i == 9 && low > 1 {
            return Err(CodecError::Count); // more than 64 bits
        }
        v |= low << (7 * i);
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(CodecError::Count) // an eleventh byte
}

/// Maps signed to unsigned so small magnitudes stay small.
pub fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

/// The inverse of [`zigzag`].
pub fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

const MS_PER_HOUR: i64 = 3_600_000;
/// Decimals must stay below 2^53 so every one converts to f64 exactly.
const MAX_MANTISSA: i64 = 1 << 53;

fn pow10(scale: u8) -> f64 {
    const P: [f64; 10] = [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9];
    P[usize::from(scale.min(9))]
}

fn hour_start(hour: i64, t: i64) -> Result<i64, CodecError> {
    hour.checked_mul(MS_PER_HOUR)
        .filter(|s| s.checked_add(MS_PER_HOUR).is_some())
        .ok_or(CodecError::OutsideHour(t))
}

/// Same reading regardless of how it is stored (`20` equals `20.00`); floats compare by bits.
fn same_value(a: &Sample, b: &Sample) -> bool {
    a.value().map(f64::to_bits) == b.value().map(f64::to_bits)
}

//! "bplist00", the binary property-list subset AirPlay uses. Card PX writes the bodies.
//!
//! Format facts come from the comments in Apple's open-source `CFBinaryPList.c`:
//! an 8-byte header "bplist00", the objects, an offset table, and a 32-byte trailer.
//! Trailer: 5 unused bytes, 1 sort-version byte, offset size (1 byte), reference size (1 byte),
//! object count (u64), top object index (u64), offset-table offset (u64), all big-endian.
//! Object marker: the high nibble is the type, the low nibble a size or length (0xF means a
//! length integer object follows). Types: 0x0_ simple (0x08 false, 0x09 true), 0x1_ integer of
//! 2^n bytes, 0x2_ real, 0x33 date, 0x4_ data, 0x5_ ASCII, 0x6_ UTF-16BE (length in units),
//! 0xA_ array, 0xD_ dictionary (all key references, then all value references).

/// A property-list value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A real number.
    Real(f64),
    /// A string.
    String(String),
    /// Raw bytes.
    Data(Vec<u8>),
    /// Seconds since 2001-01-01.
    Date(f64),
    /// An ordered list.
    Array(Vec<Value>),
    /// Key-value pairs; keeps order.
    Dict(Vec<(String, Value)>),
}

impl Value {
    /// The value under `key`, when this is a dictionary.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The integer, when this is one.
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// The real number; an Int counts too.
    pub fn as_real(&self) -> Option<f64> {
        match self {
            Value::Real(r) => Some(*r),
            // Plists often store whole numbers as integers; losing precision above 2^53 is fine here.
            Value::Int(i) => Some(*i as f64),
            _ => None,
        }
    }

    /// The string, when this is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// The bytes, when this is data.
    pub fn as_data(&self) -> Option<&[u8]> {
        match self {
            Value::Data(d) => Some(d),
            _ => None,
        }
    }

    /// The boolean, when this is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The items, when this is an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    /// A dictionary from pairs, in the given order.
    pub fn dict(pairs: Vec<(&str, Value)>) -> Value {
        Value::Dict(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
}

const HEADER: &[u8; 8] = b"bplist00";
const TRAILER_LEN: usize = 32;
const MAX_DEPTH: usize = 32;
const MAX_OBJECTS: u64 = 65_536;
/// Total objects visited while decoding; a shared child can be visited many times.
const MAX_VISITS: usize = 1_000_000;

/// Smallest number of bytes (1, 2, 4 or 8) that holds `n` unsigned.
fn width_for(n: u64) -> usize {
    if n <= 0xFF {
        1
    } else if n <= 0xFFFF {
        2
    } else if n <= 0xFFFF_FFFF {
        4
    } else {
        8
    }
}

fn push_be(out: &mut Vec<u8>, n: u64, width: usize) {
    let bytes = n.to_be_bytes();
    out.extend_from_slice(&bytes[8 - width..]);
}

fn push_int_object(out: &mut Vec<u8>, i: i64) {
    if i >= 0 {
        let width = width_for(i as u64);
        out.push(0x10 | width.trailing_zeros() as u8);
        push_be(out, i as u64, width);
    } else {
        // Negative numbers are always 8 bytes, signed.
        out.push(0x13);
        out.extend_from_slice(&i.to_be_bytes());
    }
}

fn push_marker(out: &mut Vec<u8>, high: u8, len: usize) {
    if len < 15 {
        out.push(high | len as u8);
    } else {
        out.push(high | 0x0F);
        push_int_object(out, len as i64);
    }
}

/// One object with its references still unresolved.
struct Flat {
    head: Vec<u8>,
    refs: Vec<usize>,
}

fn flatten(value: &Value, objects: &mut Vec<Flat>) -> usize {
    let index = objects.len();
    objects.push(Flat {
        head: Vec::new(),
        refs: Vec::new(),
    });
    let mut head = Vec::new();
    let mut refs = Vec::new();
    match value {
        Value::Bool(b) => head.push(if *b { 0x09 } else { 0x08 }),
        Value::Int(i) => push_int_object(&mut head, *i),
        Value::Real(r) => {
            head.push(0x23);
            head.extend_from_slice(&r.to_be_bytes());
        }
        Value::Date(d) => {
            head.push(0x33);
            head.extend_from_slice(&d.to_be_bytes());
        }
        Value::Data(d) => {
            push_marker(&mut head, 0x40, d.len());
            head.extend_from_slice(d);
        }
        Value::String(s) => {
            if s.is_ascii() {
                push_marker(&mut head, 0x50, s.len());
                head.extend_from_slice(s.as_bytes());
            } else {
                let units: Vec<u16> = s.encode_utf16().collect();
                push_marker(&mut head, 0x60, units.len());
                for u in units {
                    head.extend_from_slice(&u.to_be_bytes());
                }
            }
        }
        Value::Array(items) => {
            push_marker(&mut head, 0xA0, items.len());
            for item in items {
                refs.push(flatten(item, objects));
            }
        }
        Value::Dict(pairs) => {
            push_marker(&mut head, 0xD0, pairs.len());
            for (k, _) in pairs {
                refs.push(flatten(&Value::String(k.clone()), objects));
            }
            for (_, v) in pairs {
                refs.push(flatten(v, objects));
            }
        }
    }
    objects[index] = Flat { head, refs };
    index
}

/// Encodes a value as "bplist00".
pub fn to_bplist(value: &Value) -> Vec<u8> {
    let mut objects = Vec::new();
    flatten(value, &mut objects);
    let ref_size = width_for(objects.len().saturating_sub(1) as u64);
    let mut out = HEADER.to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for object in &objects {
        offsets.push(out.len() as u64);
        out.extend_from_slice(&object.head);
        for r in &object.refs {
            push_be(&mut out, *r as u64, ref_size);
        }
    }
    let table_offset = out.len() as u64;
    let offset_size = width_for(table_offset);
    for o in &offsets {
        push_be(&mut out, *o, offset_size);
    }
    out.extend_from_slice(&[0; 6]);
    out.push(offset_size as u8);
    out.push(ref_size as u8);
    out.extend_from_slice(&(objects.len() as u64).to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&table_offset.to_be_bytes());
    out
}

fn be_uint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b))
}

struct Parser<'a> {
    /// Everything before the offset table.
    body: &'a [u8],
    table: &'a [u8],
    offset_size: usize,
    ref_size: usize,
    count: usize,
    visiting: Vec<bool>,
    visits: usize,
}

impl Parser<'_> {
    fn slice(&self, pos: usize, len: usize) -> Result<&[u8], PlistError> {
        let end = pos.checked_add(len).ok_or(PlistError::Truncated)?;
        self.body.get(pos..end).ok_or(PlistError::Truncated)
    }

    fn offset_of(&self, index: usize) -> Result<usize, PlistError> {
        // index < count and the table holds count entries (checked in from_bplist).
        let start = index * self.offset_size;
        let raw = self
            .table
            .get(start..start + self.offset_size)
            .ok_or(PlistError::BadOffset)?;
        let offset = usize::try_from(be_uint(raw)).map_err(|_| PlistError::BadOffset)?;
        if offset < HEADER.len() || offset >= self.body.len() {
            return Err(PlistError::BadOffset);
        }
        Ok(offset)
    }

    /// Reads the length of a sized object; returns it and the position of its content.
    fn read_len(&self, pos: usize, nibble: u8) -> Result<(usize, usize), PlistError> {
        if nibble != 0x0F {
            return Ok((usize::from(nibble), pos));
        }
        let marker = *self.slice(pos, 1)?.first().ok_or(PlistError::Truncated)?;
        if marker & 0xF0 != 0x10 || marker & 0x0F > 3 {
            return Err(PlistError::Unsupported(marker));
        }
        let width = 1usize << (marker & 0x0F);
        let len = be_uint(self.slice(pos + 1, width)?);
        let len = usize::try_from(len).map_err(|_| PlistError::Truncated)?;
        // No object can be longer than the data it came from.
        if len > self.body.len() {
            return Err(PlistError::Truncated);
        }
        Ok((len, pos + 1 + width))
    }

    fn read_ref(&self, pos: usize) -> Result<usize, PlistError> {
        let raw = self.slice(pos, self.ref_size)?;
        let r = usize::try_from(be_uint(raw)).map_err(|_| PlistError::BadOffset)?;
        if r >= self.count {
            return Err(PlistError::BadOffset);
        }
        Ok(r)
    }

    fn object(&mut self, index: usize, depth: usize) -> Result<Value, PlistError> {
        if self.visiting[index] {
            return Err(PlistError::Cycle);
        }
        if depth > MAX_DEPTH {
            return Err(PlistError::TooDeep);
        }
        self.visits += 1;
        if self.visits > MAX_VISITS {
            return Err(PlistError::TooMany);
        }
        let pos = self.offset_of(index)?;
        let marker = *self.slice(pos, 1)?.first().ok_or(PlistError::Truncated)?;
        let nibble = marker & 0x0F;
        let after = pos + 1;
        match marker >> 4 {
            0x0 => match marker {
                0x08 => Ok(Value::Bool(false)),
                0x09 => Ok(Value::Bool(true)),
                _ => Err(PlistError::Unsupported(marker)),
            },
            0x1 => {
                if nibble > 4 {
                    return Err(PlistError::Unsupported(marker));
                }
                let width = 1usize << nibble;
                let raw = self.slice(after, width)?;
                if width <= 8 {
                    // 1, 2 and 4 bytes are unsigned; the 8-byte form is signed.
                    return Ok(Value::Int(be_uint(raw) as i64));
                }
                // 16 bytes: it decodes only when the high half is the sign extension of the low half.
                let low = be_uint(&raw[8..]) as i64;
                let high = be_uint(&raw[..8]);
                if (low >= 0 && high == 0) || (low < 0 && high == u64::MAX) {
                    Ok(Value::Int(low))
                } else {
                    Err(PlistError::Unsupported(marker))
                }
            }
            0x2 => match nibble {
                2 => Ok(Value::Real(f64::from(f32::from_bits(
                    be_uint(self.slice(after, 4)?) as u32,
                )))),
                3 => Ok(Value::Real(f64::from_bits(be_uint(self.slice(after, 8)?)))),
                _ => Err(PlistError::Unsupported(marker)),
            },
            0x3 if nibble == 3 => Ok(Value::Date(f64::from_bits(be_uint(self.slice(after, 8)?)))),
            0x4 => {
                let (len, start) = self.read_len(after, nibble)?;
                Ok(Value::Data(self.slice(start, len)?.to_vec()))
            }
            0x5 => {
                let (len, start) = self.read_len(after, nibble)?;
                let raw = self.slice(start, len)?;
                if !raw.is_ascii() {
                    return Err(PlistError::BadText);
                }
                String::from_utf8(raw.to_vec())
                    .map(Value::String)
                    .map_err(|_| PlistError::BadText)
            }
            0x6 => {
                let (units, start) = self.read_len(after, nibble)?;
                let raw = self.slice(start, units.checked_mul(2).ok_or(PlistError::Truncated)?)?;
                let wide: Vec<u16> = raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes(*c))
                    .collect();
                String::from_utf16(&wide)
                    .map(Value::String)
                    .map_err(|_| PlistError::BadText)
            }
            0xA => {
                let (len, start) = self.read_len(after, nibble)?;
                let refs_len = len
                    .checked_mul(self.ref_size)
                    .ok_or(PlistError::Truncated)?;
                self.slice(start, refs_len)?;
                self.visiting[index] = true;
                let result = self.array_items(start, len, depth);
                self.visiting[index] = false;
                result.map(Value::Array)
            }
            0xD => {
                let (len, start) = self.read_len(after, nibble)?;
                let refs_len = len
                    .checked_mul(self.ref_size)
                    .and_then(|n| n.checked_mul(2))
                    .ok_or(PlistError::Truncated)?;
                self.slice(start, refs_len)?;
                self.visiting[index] = true;
                let result = self.dict_entries(start, len, depth);
                self.visiting[index] = false;
                result.map(Value::Dict)
            }
            _ => Err(PlistError::Unsupported(marker)),
        }
    }

    fn array_items(
        &mut self,
        start: usize,
        len: usize,
        depth: usize,
    ) -> Result<Vec<Value>, PlistError> {
        let mut items = Vec::new();
        for i in 0..len {
            let child = self.read_ref(start + i * self.ref_size)?;
            items.push(self.object(child, depth + 1)?);
        }
        Ok(items)
    }

    fn dict_entries(
        &mut self,
        start: usize,
        len: usize,
        depth: usize,
    ) -> Result<Vec<(String, Value)>, PlistError> {
        let mut pairs = Vec::new();
        for i in 0..len {
            let key_ref = self.read_ref(start + i * self.ref_size)?;
            let value_ref = self.read_ref(start + (len + i) * self.ref_size)?;
            let key = match self.object(key_ref, depth + 1)? {
                Value::String(s) => s,
                _ => return Err(PlistError::BadText),
            };
            pairs.push((key, self.object(value_ref, depth + 1)?));
        }
        Ok(pairs)
    }
}

/// Decodes "bplist00": depth at most 32, objects at most 65,536, no cycles.
pub fn from_bplist(bytes: &[u8]) -> Result<Value, PlistError> {
    if bytes.len() < HEADER.len() || &bytes[..HEADER.len()] != HEADER {
        return Err(PlistError::NotBplist);
    }
    if bytes.len() < HEADER.len() + TRAILER_LEN {
        return Err(PlistError::Truncated);
    }
    let table_end = bytes.len() - TRAILER_LEN;
    let trailer = &bytes[table_end..];
    let offset_size = usize::from(trailer[6]);
    let ref_size = usize::from(trailer[7]);
    let count = be_uint(&trailer[8..16]);
    let top = be_uint(&trailer[16..24]);
    let table_offset = be_uint(&trailer[24..32]);
    if count > MAX_OBJECTS {
        return Err(PlistError::TooMany);
    }
    if !(1..=8).contains(&offset_size) || !(1..=8).contains(&ref_size) || count == 0 || top >= count
    {
        return Err(PlistError::BadOffset);
    }
    let count = count as usize;
    let table_offset = usize::try_from(table_offset).map_err(|_| PlistError::BadOffset)?;
    let table_len = count * offset_size;
    if table_offset < HEADER.len() || table_offset.saturating_add(table_len) > table_end {
        return Err(PlistError::BadOffset);
    }
    let mut parser = Parser {
        body: &bytes[..table_offset],
        table: &bytes[table_offset..table_offset + table_len],
        offset_size,
        ref_size,
        count,
        visiting: vec![false; count],
        visits: 0,
    };
    parser.object(top as usize, 1)
}

/// Why a property list could not be read.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum PlistError {
    /// No "bplist00" header.
    #[error("not a binary property list")]
    NotBplist,
    /// The data ends too soon.
    #[error("the property list is cut short")]
    Truncated,
    /// An offset points outside the data.
    #[error("a property-list offset is out of range")]
    BadOffset,
    /// An object refers back to itself.
    #[error("the property list has a cycle")]
    Cycle,
    /// Nested more than 32 levels.
    #[error("the property list is nested too deeply")]
    TooDeep,
    /// More than 65,536 objects.
    #[error("the property list has too many objects")]
    TooMany,
    /// An object type this reader does not handle.
    #[error("unsupported property-list object {0:#04x}")]
    Unsupported(u8),
    /// A string that is not valid text.
    #[error("a property-list string is not valid text")]
    BadText,
}

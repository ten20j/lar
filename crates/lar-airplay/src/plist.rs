//! "bplist00", the binary property-list subset AirPlay uses. Card PX writes the bodies.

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
        let _ = key;
        todo!("card PX")
    }

    /// The integer, when this is one.
    pub fn as_int(&self) -> Option<i64> {
        todo!("card PX")
    }

    /// The real number; an Int counts too.
    pub fn as_real(&self) -> Option<f64> {
        todo!("card PX")
    }

    /// The string, when this is one.
    pub fn as_str(&self) -> Option<&str> {
        todo!("card PX")
    }

    /// The bytes, when this is data.
    pub fn as_data(&self) -> Option<&[u8]> {
        todo!("card PX")
    }

    /// The boolean, when this is one.
    pub fn as_bool(&self) -> Option<bool> {
        todo!("card PX")
    }

    /// The items, when this is an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        todo!("card PX")
    }

    /// A dictionary from pairs, in the given order.
    pub fn dict(pairs: Vec<(&str, Value)>) -> Value {
        let _ = pairs;
        todo!("card PX")
    }
}

/// Encodes a value as "bplist00".
pub fn to_bplist(value: &Value) -> Vec<u8> {
    let _ = value;
    todo!("card PX")
}

/// Decodes "bplist00": depth at most 32, objects at most 65,536, no cycles.
pub fn from_bplist(bytes: &[u8]) -> Result<Value, PlistError> {
    let _ = bytes;
    todo!("card PX")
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

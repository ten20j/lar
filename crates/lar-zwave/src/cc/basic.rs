//! Basic (0x20): Set and Report parsing (card CC).
//! Source: Z-Wave Alliance Application CC specification, Basic CC: Set 0x01, Get 0x02, Report 0x03.

use super::{CcError, Report};

/// Reads a Basic command. Only Set and Report carry a value.
pub(super) fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("basic"));
    }
    match cmd[1] {
        0x01 | 0x03 => match cmd.get(2) {
            Some(&value) => Ok(Some(Report::Basic { value })),
            None => Err(CcError::Short("basic value")),
        },
        _ => Ok(None),
    }
}

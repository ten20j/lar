//! Binary Sensor (0x30): Report parsing (card CC).
//! Source: Z-Wave Alliance Application CC specification, Binary Sensor CC: Report 0x03 (value
//! 0x00 or 0xFF; v2 adds a sensor type byte, which Lar ignores).

use super::{CcError, Report};

/// Reads a Binary Sensor command.
pub(super) fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("binary sensor"));
    }
    if cmd[1] != 0x03 {
        return Ok(None);
    }
    match cmd.get(2) {
        None => Err(CcError::Short("binary sensor report")),
        Some(0x00) => Ok(Some(Report::BinarySensor { value: false })),
        Some(0xFF) => Ok(Some(Report::BinarySensor { value: true })),
        Some(other) => Err(CcError::Bad(format!("binary sensor value {other:#04x}"))),
    }
}

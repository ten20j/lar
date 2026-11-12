//! Device Reset Locally (0x5A): Notification parsing (card CC).
//! Source: Z-Wave Alliance Application CC specification, Device Reset Locally CC: Notification 0x01.

use super::{CcError, Report};

/// Reads a Device Reset Locally command.
pub(super) fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("device reset locally"));
    }
    if cmd[1] == 0x01 {
        Ok(Some(Report::DeviceResetLocally))
    } else {
        Ok(None)
    }
}

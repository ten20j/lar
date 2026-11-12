//! Battery (0x80): the Get Lar sends and the Report parser (card CC).
//! Source: Z-Wave Alliance Application CC specification, Battery CC (Get 0x02, Report 0x03).

use super::{CcError, Report, ids};

const GET: u8 = 0x02;
const REPORT: u8 = 0x03;

/// Battery Get.
pub fn battery_get() -> Vec<u8> {
    vec![ids::BATTERY, GET]
}

/// Reads a Battery command. 0xFF means "low battery warning" and becomes level 0 with `low` set.
pub(super) fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("battery"));
    }
    if cmd[1] != REPORT {
        return Ok(None);
    }
    let Some(&level) = cmd.get(2) else {
        return Err(CcError::Short("battery report"));
    };
    match level {
        0..=100 => Ok(Some(Report::Battery { level, low: false })),
        0xFF => Ok(Some(Report::Battery {
            level: 0,
            low: true,
        })),
        other => Err(CcError::Bad(format!("battery level {other:#04x}"))),
    }
}

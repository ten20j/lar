//! Association (0x85): the commands Lar sends to set the lifeline, and the report it reads (card CC).
//! Source: Z-Wave Alliance Application CC specification, Association CC: Set 0x01, Get 0x02,
//! Report 0x03 (group, max nodes, reports to follow, node ids).

use super::{CcError, Report, ids};
use crate::NodeId;

const SET: u8 = 0x01;
const GET: u8 = 0x02;
const REPORT: u8 = 0x03;

/// Association Set. Node ids that do not fit in one byte are left out (8-bit ids, D62).
pub fn association_set(group: u8, nodes: &[NodeId]) -> Vec<u8> {
    let mut v = vec![ids::ASSOCIATION, SET, group];
    v.extend(nodes.iter().filter_map(|n| u8::try_from(*n).ok()));
    v
}

/// Association Get.
pub fn association_get(group: u8) -> Vec<u8> {
    vec![ids::ASSOCIATION, GET, group]
}

/// Reads an Association command.
pub(super) fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("association"));
    }
    if cmd[1] != REPORT {
        return Ok(None);
    }
    if cmd.len() < 5 {
        return Err(CcError::Short("association report"));
    }
    Ok(Some(Report::Association {
        group: cmd[2],
        nodes: cmd[5..].iter().map(|n| NodeId::from(*n)).collect(),
    }))
}

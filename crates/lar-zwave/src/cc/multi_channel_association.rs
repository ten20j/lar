//! Multi Channel Association (0x8E): the commands Lar sends to set the lifeline, and the report
//! it reads (card CC).
//! Source: Z-Wave Alliance Application CC specification, Multi Channel Association CC: Set 0x01,
//! Get 0x02, Report 0x03. Node ids come first; a 0x00 marker starts the (node, endpoint) pairs.

use super::{CcError, Report, ids};
use crate::NodeId;

const SET: u8 = 0x01;
const GET: u8 = 0x02;
const REPORT: u8 = 0x03;
const MARKER: u8 = 0x00;

/// Multi Channel Association Set (plain node ids only, no endpoints).
pub fn multi_channel_association_set(group: u8, nodes: &[NodeId]) -> Vec<u8> {
    let mut v = vec![ids::MULTI_CHANNEL_ASSOCIATION, SET, group];
    v.extend(nodes.iter().filter_map(|n| u8::try_from(*n).ok()));
    v
}

/// Multi Channel Association Get.
pub fn multi_channel_association_get(group: u8) -> Vec<u8> {
    vec![ids::MULTI_CHANNEL_ASSOCIATION, GET, group]
}

/// Reads a Multi Channel Association command. Endpoint destinations after the marker are ignored.
pub(super) fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("multi channel association"));
    }
    if cmd[1] != REPORT {
        return Ok(None);
    }
    if cmd.len() < 5 {
        return Err(CcError::Short("multi channel association report"));
    }
    let nodes = cmd[5..]
        .iter()
        .take_while(|b| **b != MARKER)
        .map(|n| NodeId::from(*n))
        .collect();
    Ok(Some(Report::Association {
        group: cmd[2],
        nodes,
    }))
}

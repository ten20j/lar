//! Supervision (0x6C): the Get Lar answers, and the Report it sends (card CC).

#![allow(unused_variables)] // bodies are `todo!()` until card CC

/// A Supervision Get, with the command it wraps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupervisionGet {
    /// The session id to answer with.
    pub session_id: u8,
    /// The sender wants status updates.
    pub status_updates: bool,
    /// The wrapped command.
    pub inner: Vec<u8>,
}

/// Reads a Supervision Get. `Ok(None)`: some other Supervision command.
pub fn parse_supervision_get(cmd: &[u8]) -> Result<Option<SupervisionGet>, crate::cc::CcError> {
    todo!("card CC")
}

/// A Supervision Report with status SUCCESS for `session_id`.
pub fn supervision_report_success(session_id: u8) -> Vec<u8> {
    todo!("card CC")
}

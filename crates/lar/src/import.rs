//! `lar import dyson`: writes `plugins/dyson.yaml` and its secrets (Phase 2 plan D21; card IC).
//! Needs no running hub.

use std::process::ExitCode;

use crate::DysonImportArgs;

/// Runs `lar import dyson`.
pub fn dyson(args: &DysonImportArgs) -> ExitCode {
    let _ = args;
    todo!("card IC")
}

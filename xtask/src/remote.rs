//! Running the harness on a remote host over ssh. Stub: card J implements it.
//!
//! Card H's `idle.rs` and `startup.rs` call these when `--host` is given, so J can fill them
//! in without editing H's files.

// Called from idle.rs and startup.rs once card H lands.
#![allow(dead_code)]

/// `cargo xtask idle --host <alias>`.
pub fn idle(_args: &crate::IdleArgs) -> anyhow::Result<()> {
    anyhow::bail!("idle --host: not implemented yet (card J)")
}

/// `cargo xtask startup --host <alias>`.
pub fn startup(_args: &crate::StartupArgs) -> anyhow::Result<()> {
    anyhow::bail!("startup --host: not implemented yet (card J)")
}

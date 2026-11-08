//! The commands that talk to a running hub over its API. Stubs: card CLI fills these in.
//!
//! Exit codes for `run` and `call`: 0 on success (`Ok`, `Stopped` or `ConditionsFalse`), 1 when the
//! run or call failed, 2 when Lar can't be reached or rejects the token.

use std::process::ExitCode;

use crate::{ClientArgs, ServiceAction};

/// `lar run <automation_id>`: waits for the run and prints the outcome and trace.
pub fn run(_client: &ClientArgs, _automation_id: &str) -> ExitCode {
    todo!("card CLI")
}

/// `lar call <domain.name> [--target <entity_id>]... [--data <json>]`: prints the response JSON.
pub fn call(
    _client: &ClientArgs,
    _action: &str,
    _targets: &[String],
    _data: Option<&str>,
) -> ExitCode {
    todo!("card CLI")
}

/// `lar status`: plugins, automations and the entity count.
pub fn status(_client: &ClientArgs) -> ExitCode {
    todo!("card CLI")
}

/// `lar password`: reads one line from stdin and sets the UI password.
pub fn password(_client: &ClientArgs) -> ExitCode {
    todo!("card CLI")
}

/// `lar service install|uninstall|status`, through `lar-platform`.
pub fn service(_client: &ClientArgs, _action: ServiceAction) -> ExitCode {
    todo!("card CLI")
}

//! The monitor: alerts when an automation fails or a plugin stays down, and the post-run
//! reports of the first week. Stub: card M fills this in.

use std::sync::Arc;

use jiff::tz::TimeZone;
use lar_config::MonitorConfig;
use lar_core::{ActionDispatcher, Bus, Clock};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// What the monitor needs from the rest of the program.
pub struct MonitorDeps {
    /// Where `AutomationRan` and `PluginHealth` events come from.
    pub bus: Bus,
    /// Where alerts go (the `notify` actions from the config).
    pub dispatcher: Arc<dyn ActionDispatcher>,
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The home time zone, for `report_every_run_until`.
    pub tz: TimeZone,
    /// Cancelled at shutdown.
    pub cancel: CancellationToken,
}

/// Starts the monitor task.
pub fn spawn(_config: MonitorConfig, _deps: MonitorDeps) -> JoinHandle<()> {
    todo!("card M")
}

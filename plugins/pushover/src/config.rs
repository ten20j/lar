//! The contents of `plugins/pushover.yaml`. Doc comments here become the settings form's help text.

use schemars::JsonSchema;
use serde::Deserialize;

/// Pushover's production API.
pub const DEFAULT_API_BASE: &str = "https://api.pushover.net";

fn default_api_base() -> String {
    DEFAULT_API_BASE.to_string()
}

/// The contents of `plugins/pushover.yaml`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PushoverConfig {
    /// The API token of your Pushover application.
    #[schemars(extend("writeOnly" = true))]
    pub token: String,
    /// Your Pushover user key (or a group key).
    #[schemars(extend("writeOnly" = true))]
    pub user: String,
    /// Send only to this one of your devices. Leave empty for all of them.
    #[serde(default)]
    pub device: Option<String>,
    /// The default notification sound, for example `pushover`. Leave empty for your own default.
    #[serde(default)]
    pub sound: Option<String>,
    /// The API's base URL. Change it only for tests.
    #[serde(default = "default_api_base")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub api_base: String,
}

//! The contents of `plugins/home_connect.yaml`. Doc comments here become the settings form's help text.

use schemars::JsonSchema;
use serde::Deserialize;

/// Home Connect's production API.
pub const DEFAULT_API_BASE: &str = "https://api.home-connect.com";
/// What Lar asks the user to approve on `verify.home-connect.com`.
pub const DEFAULT_SCOPE: &str = "IdentifyAppliance Monitor Control Settings";

fn default_scope() -> String {
    DEFAULT_SCOPE.to_string()
}

fn default_api_base() -> String {
    DEFAULT_API_BASE.to_string()
}

fn default_stream_timeout_secs() -> u64 {
    120
}

/// The contents of `plugins/home_connect.yaml`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HomeConnectConfig {
    /// The Client ID of your app on developer.home-connect.com.
    pub client_id: String,
    /// The Client Secret of that app.
    #[schemars(extend("writeOnly" = true))]
    pub client_secret: String,
    /// The permissions to ask for when signing in. The default is enough for everything Lar does.
    #[serde(default = "default_scope")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub scope: String,
    /// The API's base URL. Change it only to point at the Home Connect simulator or a test server.
    #[serde(default = "default_api_base")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub api_base: String,
    /// Reconnect the event stream when nothing, keep-alives included, arrives for this many seconds.
    #[serde(default = "default_stream_timeout_secs")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub stream_timeout_secs: u64,
}

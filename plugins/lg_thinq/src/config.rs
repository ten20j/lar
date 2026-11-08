//! The contents of `plugins/lg_thinq.yaml`. Doc comments here become the settings form's help text.

use schemars::JsonSchema;
use serde::Deserialize;

/// Which LG server region the account lives in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Region {
    /// The Americas.
    #[default]
    Aic,
    /// Europe, the Middle East and Africa.
    Eic,
    /// Korea.
    Kic,
}

fn default_country() -> String {
    "US".to_string()
}

fn default_region() -> Region {
    Region::Aic
}

fn default_poll_interval_secs() -> u64 {
    600
}

/// The contents of `plugins/lg_thinq.yaml`.
#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LgThinqConfig {
    /// A personal access token from the LG ThinQ Connect developer site.
    #[schemars(extend("writeOnly" = true))]
    pub access_token: String,
    /// Your two-letter country code, for example US.
    #[serde(default = "default_country")]
    pub country: String,
    /// The LG server region for that country. Almost everyone in the US wants the default.
    #[serde(default = "default_region")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub region: Region,
    /// How often to read the appliances' state in the background, in seconds. 0 reads only on demand.
    #[serde(default = "default_poll_interval_secs")]
    pub poll_interval_secs: u64,
    /// The API's base URL. When set it replaces the one derived from `region`; for tests and proxies.
    #[serde(default)]
    #[schemars(extend("x-lar-advanced" = true))]
    pub api_base: Option<String>,
}

// Hand-written so `{:?}` can never print the access token (plan rule 6).
impl std::fmt::Debug for LgThinqConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LgThinqConfig")
            .field("access_token", &"<secret>")
            .field("country", &self.country)
            .field("region", &self.region)
            .field("poll_interval_secs", &self.poll_interval_secs)
            .field("api_base", &self.api_base)
            .finish()
    }
}

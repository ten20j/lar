//! Parsing of HA's duration spellings (`"00:02:00"`, seconds, `{minutes: 2}`). Stub until card C1.

use std::time::Duration;

use serde::Deserializer;

/// `deserialize_with` for fixed durations that cannot be templates (`catch_up`, `plugin_down_after`).
pub fn fixed<'de, D: Deserializer<'de>>(_deserializer: D) -> Result<Duration, D::Error> {
    todo!("card C1")
}

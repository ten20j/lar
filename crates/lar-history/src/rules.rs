//! Which entities are recorded, and how (Phase 3 plan section 5.7, D35). Card RU fills this in.
// CARD RU: delete this line once the bodies are in.
#![allow(unused_variables)]

use std::time::Duration;

use lar_config::{EntityRule, HistoryConfig, KeepRaw};

/// The rules that apply to one entity.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityRules {
    /// Record nothing.
    pub exclude: bool,
    /// How long raw readings are kept.
    pub keep_raw: KeepRaw,
    /// Save at most one reading per interval; zero = no limit.
    pub min_interval: Duration,
    /// Drop a reading closer than this to the last saved one; zero = keep all.
    pub min_change: f64,
}

/// All rules, resolved once from the config.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    /// The top-level `keep_raw`.
    keep_raw: KeepRaw,
    /// Globs that exclude an entity.
    exclude: Vec<String>,
    /// Per-entity rules, sorted so the first match wins (D35).
    rules: Vec<(String, EntityRule)>,
}

impl Rules {
    /// Builds the rules, or lists every bad glob.
    pub fn from_config(c: &HistoryConfig) -> Result<Rules, Vec<String>> {
        todo!("card RU")
    }

    /// The most specific rule for this entity (D35).
    pub fn for_entity(&self, entity_id: &str) -> EntityRules {
        todo!("card RU")
    }
}

/// Nothing excluded, keep_raw 365d, no min_interval, no min_change.
impl Default for Rules {
    fn default() -> Self {
        Self {
            keep_raw: KeepRaw::For(Duration::from_secs(365 * 24 * 3600)),
            exclude: Vec::new(),
            rules: Vec::new(),
        }
    }
}

/// Matches `*` (any run, including empty) and `?` (one character); everything else literally.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    todo!("card RU")
}

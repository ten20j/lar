//! Which entities are recorded, and how (Phase 3 plan section 5.7, D35). Card RU fills this in.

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
        let bad = lar_config::history::validate(c);
        if !bad.is_empty() {
            return Err(bad);
        }
        let mut rules: Vec<(String, EntityRule)> = c
            .entities
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // Best first: wildcard-free keys, then most literal characters, then alphabetical.
        rules.sort_by(|(a, _), (b, _)| {
            (has_wildcard(a), std::cmp::Reverse(literals(a)), a.as_str()).cmp(&(
                has_wildcard(b),
                std::cmp::Reverse(literals(b)),
                b.as_str(),
            ))
        });
        Ok(Rules {
            keep_raw: c.keep_raw,
            exclude: c.exclude.clone(),
            rules,
        })
    }

    /// The most specific rule for this entity (D35).
    pub fn for_entity(&self, entity_id: &str) -> EntityRules {
        let excluded = self.exclude.iter().any(|g| glob_match(g, entity_id));
        let winner = self
            .rules
            .iter()
            .find(|(pattern, _)| glob_match(pattern, entity_id))
            .map(|(_, rule)| rule);
        EntityRules {
            exclude: excluded || winner.and_then(|r| r.exclude).unwrap_or(false),
            keep_raw: winner.and_then(|r| r.keep_raw).unwrap_or(self.keep_raw),
            min_interval: winner.and_then(|r| r.min_interval).unwrap_or_default(),
            min_change: winner.and_then(|r| r.min_change).unwrap_or(0.0),
        }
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
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // Iterative matching with one backtrack point: linear memory, no recursion.
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

fn has_wildcard(pattern: &str) -> bool {
    pattern.contains(['*', '?'])
}

/// Characters that must match exactly (everything but `*` and `?`).
fn literals(pattern: &str) -> usize {
    pattern.chars().filter(|c| !matches!(c, '*' | '?')).count()
}

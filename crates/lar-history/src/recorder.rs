//! What to record: the pure recorder (Phase 3 plan section 5.6, D31-D35, D39). Card RE fills this in.
// CARD RE: delete this line once the bodies are in.
#![allow(unused_variables, dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use jiff::Timestamp;
use lar_plugin_api::State;

use crate::rules::EntityRules;
use crate::{Op, SeriesKey};

/// Rules resolved per entity; the closure is `Rules::for_entity` in production (WR wires it).
pub type RuleFn = Box<dyn Fn(&str) -> EntityRules + Send>;

/// A reading already saved or held back by `min_interval`.
struct Reading {
    at_ms: i64,
    raw: Option<String>,
    value: Option<f64>,
}

/// One measurement entity's open 5-minute window (D34).
struct Window {
    start_s: i64,
    cur: Option<f64>,
    since_ms: i64,
    sum: f64,
    secs: f64,
    min: f64,
    max: f64,
}

/// Everything remembered about one entity.
struct Tracked {
    rules: EntityRules,
    key: SeriesKey,
    last_text: Option<String>,
    last_offered: Option<String>,
    saved: Option<Reading>,
    held: Option<Reading>,
    window: Option<Window>,
}

/// Decides what each state change adds to history; touches no clock, file or thread.
pub struct Recorder {
    rules: RuleFn,
    entities: HashMap<String, Tracked>,
    newest_event_ms: Option<i64>,
    started_ms: Option<i64>,
}

impl Recorder {
    /// A recorder that asks `rules` for each entity's rules the first time it sees it.
    pub fn new(rules: RuleFn) -> Self {
        Self {
            rules,
            entities: HashMap::new(),
            newest_event_ms: None,
            started_ms: None,
        }
    }

    /// D39: offers every restored state with its own `last_changed`.
    pub fn start(&mut self, now: Timestamp, states: &[Arc<State>]) -> Vec<Op> {
        todo!("card RE")
    }

    /// One state change from the bus.
    pub fn on_change(&mut self, new: &Arc<State>) -> Vec<Op> {
        todo!("card RE")
    }

    /// Closes finished statistics windows and releases held readings.
    pub fn tick(&mut self, now: Timestamp) -> Vec<Op> {
        todo!("card RE")
    }

    /// D39: after the bus lagged, writes a gap row and offers every current state.
    pub fn resync(&mut self, now: Timestamp, states: &[Arc<State>]) -> Vec<Op> {
        todo!("card RE")
    }

    /// D34: on a clean shutdown, saves held readings and the partial windows.
    pub fn finish(&mut self, now: Timestamp) -> Vec<Op> {
        todo!("card RE")
    }

    /// How many entities are being tracked.
    pub fn tracked(&self) -> usize {
        self.entities.len()
    }
}

/// D31: the series key a state belongs to.
pub fn classify(state: &State) -> SeriesKey {
    todo!("card RE")
}

/// D34: numeric and `state_class` is "measurement".
pub fn has_statistics(state: &State) -> bool {
    todo!("card RE")
}

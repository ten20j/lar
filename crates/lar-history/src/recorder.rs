//! What to record: the pure recorder (Phase 3 plan section 5.6, D31-D35, D39).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use jiff::Timestamp;
use lar_plugin_api::State;

use crate::rules::EntityRules;
use crate::{Op, SeriesKey, SeriesKind, window_of};

/// Rules resolved per entity; the closure is `Rules::for_entity` in production (WR wires it).
pub type RuleFn = Box<dyn Fn(&str) -> EntityRules + Send>;

/// Statistics windows are 5 minutes long.
const WINDOW_S: i64 = 300;
/// More ended windows than this (a day) means Lar was stopped or asleep: the time is a gap.
const MAX_CATCH_UP: i64 = 288;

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

/// A state's number as the codec stores it, or `None` for a gap.
fn number(s: &str) -> Option<f64> {
    crate::codec::Sample::parse(s).value()
}

impl Window {
    /// A window holding `t`, carrying `cur` in from `t`.
    fn open(t: i64, cur: Option<f64>) -> Self {
        Self {
            start_s: window_of(t),
            cur,
            since_ms: t,
            sum: 0.0,
            secs: 0.0,
            min: cur.unwrap_or(f64::INFINITY),
            max: cur.unwrap_or(f64::NEG_INFINITY),
        }
    }

    /// Accounts for the time since `since_ms` at the current value; earlier times count as `since_ms`.
    fn advance(&mut self, t: i64) {
        let t = t.max(self.since_ms);
        if let Some(c) = self.cur {
            let dt = (t - self.since_ms) as f64 / 1000.0;
            self.sum += c * dt;
            self.secs += dt;
        }
        self.since_ms = t;
    }

    fn end_ms(&self) -> i64 {
        (self.start_s + WINDOW_S) * 1000
    }

    /// Restarts min and max from the carried value.
    fn reset_range(&mut self) {
        self.min = self.cur.unwrap_or(f64::INFINITY);
        self.max = self.cur.unwrap_or(f64::NEG_INFINITY);
    }

    /// Closes the open window at its end, emitting its row if it covered any numeric time.
    fn close(&mut self, key: &SeriesKey, ops: &mut Vec<Op>) {
        self.advance(self.end_ms());
        self.emit(key, ops);
        self.start_s += WINDOW_S;
        self.reset_range();
    }

    /// Emits the row for what has accumulated (possibly partial) and clears the sums.
    fn emit(&mut self, key: &SeriesKey, ops: &mut Vec<Op>) {
        if self.secs > 0.0 {
            ops.push(Op::Stat5m {
                key: key.clone(),
                start_s: self.start_s,
                mean: self.sum / self.secs,
                min: self.min,
                max: self.max,
                secs: self.secs,
            });
        }
        self.sum = 0.0;
        self.secs = 0.0;
    }

    /// Closes every window that ended at or before `t`.
    fn close_until(&mut self, t: i64, key: &SeriesKey, ops: &mut Vec<Op>) {
        if t < self.end_ms() {
            return;
        }
        let ended = (window_of(t) - self.start_s) / WINDOW_S;
        if ended > MAX_CATCH_UP {
            self.close(key, ops);
            self.start_s = window_of(t);
            self.since_ms = self.start_s * 1000;
            self.reset_range();
        } else {
            while t >= self.end_ms() {
                self.close(key, ops);
            }
        }
    }

    /// Records value `v` (None = gap) starting at `t`.
    fn add(&mut self, v: Option<f64>, t: i64) {
        self.advance(t);
        self.cur = v;
        if let Some(v) = v {
            self.min = self.min.min(v);
            self.max = self.max.max(v);
        }
    }
}

impl Tracked {
    fn save(&mut self, r: Reading, ops: &mut Vec<Op>) {
        ops.push(Op::Reading {
            key: self.key.clone(),
            at_ms: r.at_ms,
            raw: r.raw.clone(),
        });
        self.saved = Some(r);
    }

    /// Saves the held reading if `min_interval` allows and it differs enough from the last saved.
    fn release(&mut self, t: i64, ops: &mut Vec<Op>) {
        let (Some(held), Some(saved)) = (&self.held, &self.saved) else {
            return;
        };
        let interval = i64::try_from(self.rules.min_interval.as_millis()).unwrap_or(i64::MAX);
        if interval > 0 && t < saved.at_ms.saturating_add(interval) {
            return;
        }
        let too_close = match (held.value, saved.value) {
            (Some(a), Some(b)) => (a - b).abs() < self.rules.min_change,
            _ => false,
        };
        if let Some(h) = self.held.take()
            && !too_close
        {
            self.save(h, ops);
        }
    }

    /// D33: a new series: save what is held, close the statistics, forget the rest.
    fn restart(&mut self, key: SeriesKey, t: i64, ops: &mut Vec<Op>) {
        if let Some(h) = self.held.take() {
            self.save(h, ops);
        }
        if let Some(mut w) = self.window.take() {
            w.advance(t);
            w.emit(&self.key, ops);
        }
        self.key = key;
        self.last_text = None;
        self.last_offered = None;
        self.saved = None;
    }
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
        let now_ms = now.as_millisecond();
        self.started_ms = Some(now_ms);
        let mut ops = Vec::new();
        for s in states {
            self.apply(s, Some(now_ms), &mut ops);
        }
        ops
    }

    /// One state change from the bus.
    pub fn on_change(&mut self, new: &Arc<State>) -> Vec<Op> {
        let mut ops = Vec::new();
        self.apply(new, None, &mut ops);
        ops
    }

    /// Closes finished statistics windows and releases held readings.
    pub fn tick(&mut self, now: Timestamp) -> Vec<Op> {
        let now_ms = now.as_millisecond();
        let mut ops = Vec::new();
        // Sorted so the output order doesn't depend on hashing.
        let mut all: Vec<_> = self.entities.iter_mut().collect();
        all.sort_by(|a, b| a.0.cmp(b.0));
        for (_, tr) in all {
            if let Some(w) = tr.window.as_mut() {
                w.close_until(now_ms, &tr.key, &mut ops);
            }
            tr.release(now_ms, &mut ops);
        }
        ops
    }

    /// D39: after the bus lagged, writes a gap row and offers every current state.
    pub fn resync(&mut self, now: Timestamp, states: &[Arc<State>]) -> Vec<Op> {
        let now_ms = now.as_millisecond();
        let from_ms = self.newest_event_ms.or(self.started_ms).unwrap_or(now_ms);
        let mut ops = vec![Op::Gap {
            from_ms,
            to_ms: now_ms,
        }];
        for s in states {
            self.apply(s, None, &mut ops);
        }
        // The next lag starts counting from here, not from the old event.
        self.newest_event_ms = Some(now_ms.max(self.newest_event_ms.unwrap_or(now_ms)));
        ops
    }

    /// D34: on a clean shutdown, saves held readings and the partial windows.
    pub fn finish(&mut self, now: Timestamp) -> Vec<Op> {
        let now_ms = now.as_millisecond();
        let mut ops = Vec::new();
        let mut all: Vec<_> = self.entities.iter_mut().collect();
        all.sort_by(|a, b| a.0.cmp(b.0));
        for (_, tr) in all {
            if let Some(h) = tr.held.take() {
                tr.save(h, &mut ops);
            }
            if let Some(w) = tr.window.as_mut() {
                w.close_until(now_ms, &tr.key, &mut ops);
                w.advance(now_ms);
                w.emit(&tr.key, &mut ops);
            }
        }
        ops
    }

    /// How many entities are being tracked.
    pub fn tracked(&self) -> usize {
        self.entities.len()
    }

    /// Handles one state; `start_now` is set while offering restored states at startup.
    fn apply(&mut self, new: &Arc<State>, start_now: Option<i64>, ops: &mut Vec<Op>) {
        let t = new.last_changed.as_millisecond();
        self.newest_event_ms = Some(self.newest_event_ms.map_or(t, |n| n.max(t)));
        let id = new.entity_id.as_str();
        // An `unavailable` or `unknown` state usually comes without the unit and `state_class`
        // (a plugin that lost its device), so classifying it would start a text series on every
        // disconnect. It stays in the entity's current series as a gap; before any real state,
        // the kind isn't known and the gap before the first data is implicit anyway.
        let availability_gap = matches!(new.state.as_str(), "unavailable" | "unknown");
        let key = match self.entities.get(id) {
            Some(tr) if availability_gap => tr.key.clone(),
            None if availability_gap => return,
            _ => classify(new),
        };
        let tr = match self.entities.entry(id.to_owned()) {
            Entry::Occupied(o) => o.into_mut(),
            Entry::Vacant(v) => {
                let rules = (self.rules)(id);
                if rules.exclude {
                    return;
                }
                v.insert(Tracked {
                    rules,
                    key: key.clone(),
                    last_text: None,
                    last_offered: None,
                    saved: None,
                    held: None,
                    window: None,
                })
            }
        };
        if tr.key != key {
            tr.restart(key, t, ops);
        }
        if tr.key.kind == SeriesKind::Text {
            if tr.last_text.as_deref() != Some(new.state.as_str()) {
                tr.last_text = Some(new.state.clone());
                ops.push(Op::Text {
                    key: tr.key.clone(),
                    at_ms: t,
                    state: Arc::clone(new),
                });
            }
            return;
        }
        if tr.last_offered.as_deref() == Some(new.state.as_str()) {
            return;
        }
        tr.last_offered = Some(new.state.clone());
        let v = number(&new.state);
        // A gap keeps an open statistics window going (as a gap), whatever its attributes say.
        let stats = if availability_gap {
            tr.window.is_some()
        } else {
            has_statistics(new)
        };
        if stats {
            if let (Some(now), None) = (start_now, &tr.window) {
                tr.window = Some(Window::open(now, v));
            } else {
                let w = tr.window.get_or_insert_with(|| Window::open(t, None));
                w.close_until(t, &tr.key, ops);
                w.add(v, t);
            }
        }
        // A gap after a gap (`unknown` then `unavailable`) changes nothing a reading can show.
        if v.is_none() && tr.held.is_none() && tr.saved.as_ref().is_some_and(|s| s.value.is_none())
        {
            return;
        }
        let r = Reading {
            at_ms: t,
            raw: v.map(|_| new.state.clone()),
            value: v,
        };
        let saved_number = tr.saved.as_ref().is_some_and(|s| s.value.is_some());
        if start_now.is_some() || v.is_none() || !saved_number {
            if let Some(h) = tr.held.take() {
                tr.save(h, ops);
            }
            tr.save(r, ops);
        } else {
            tr.held = Some(r);
            tr.release(t, ops);
        }
    }
}

/// D31: the series key a state belongs to.
pub fn classify(state: &State) -> SeriesKey {
    let numeric = matches!(
        state.entity_id.domain(),
        "sensor" | "number" | "input_number"
    ) && (state.attributes.contains_key("state_class")
        || state.attributes.contains_key("unit_of_measurement"));
    let (kind, unit) = if numeric {
        let unit = state
            .attributes
            .get("unit_of_measurement")
            .and_then(|u| u.as_str())
            .unwrap_or("");
        (SeriesKind::Numeric, unit.to_owned())
    } else {
        (SeriesKind::Text, String::new())
    };
    SeriesKey {
        entity_id: state.entity_id.as_str().to_owned(),
        kind,
        unit,
    }
}

/// D34: numeric and `state_class` is "measurement".
pub fn has_statistics(state: &State) -> bool {
    classify(state).kind == SeriesKind::Numeric
        && state.attributes.get("state_class").and_then(|c| c.as_str()) == Some("measurement")
}

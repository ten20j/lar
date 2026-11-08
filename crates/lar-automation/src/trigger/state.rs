//! `trigger: state` and `trigger: numeric_state`: one watcher task per trigger, listening on the
//! bus. The task subscribes before `arm` returns, so no change after arming is missed.
//!
//! Rules follow Home Assistant's. `for` timers are kept per entity; a later change that no longer
//! matches cancels the timer, while an attribute-only change leaves it running.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use jiff::tz::TimeZone;
use lar_config::{DurationSpec, Trigger};
use lar_core::Clock;
use lar_plugin_api::{Event, State};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

use super::{ArmCtx, Location, NextSlot, TriggerEvent, trigger_id};
use crate::template::Templates;
use crate::vars::Vars;

type Timers = FuturesUnordered<Pin<Box<dyn Future<Output = (String, u64)> + Send>>>;

/// What differs between the two trigger kinds.
enum Kind {
    State {
        from: Option<Vec<Option<String>>>,
        to: Option<Vec<Option<String>>>,
        not_from: Vec<String>,
        not_to: Vec<String>,
    },
    Numeric {
        value_template: Option<String>,
        above: Option<f64>,
        below: Option<f64>,
    },
}

/// A trigger's settings, unpacked once at arm time.
struct Cfg {
    idx: usize,
    id: String,
    entities: Vec<String>,
    attribute: Option<String>,
    for_: Option<DurationSpec>,
    kind: Kind,
}

impl Cfg {
    fn platform(&self) -> &'static str {
        match self.kind {
            Kind::State { .. } => "state",
            Kind::Numeric { .. } => "numeric_state",
        }
    }
}

/// A match waiting out its `for`.
struct Pending {
    generation: u64,
    event: TriggerEvent,
}

struct Watcher {
    cfg: Cfg,
    automation: String,
    clock: Arc<dyn Clock>,
    tz: TimeZone,
    templates: Arc<Templates>,
    tx: mpsc::Sender<TriggerEvent>,
    pending: BTreeMap<String, Pending>,
    timers: Timers,
    next_generation: u64,
}

/// Arms a `Trigger::State` or `Trigger::NumericState`.
pub async fn arm(
    t: &Trigger,
    idx: usize,
    ctx: &ArmCtx,
    tx: mpsc::Sender<TriggerEvent>,
    _next: NextSlot,
) -> Result<(), String> {
    let (entities, attribute, for_, kind) = match t {
        Trigger::State {
            entity_id,
            attribute,
            from,
            to,
            not_from,
            not_to,
            for_,
            ..
        } => (
            entity_id,
            attribute,
            for_,
            Kind::State {
                from: from.clone(),
                to: to.clone(),
                not_from: not_from.clone(),
                not_to: not_to.clone(),
            },
        ),
        Trigger::NumericState {
            entity_id,
            attribute,
            value_template,
            above,
            below,
            for_,
            ..
        } => (
            entity_id,
            attribute,
            for_,
            Kind::Numeric {
                value_template: value_template.clone(),
                above: *above,
                below: *below,
            },
        ),
        _ => return Err("not a state trigger".into()),
    };
    let problems = validate(t, ctx.location.as_ref());
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    if let Kind::Numeric {
        value_template: Some(vt),
        ..
    } = &kind
    {
        ctx.templates.check(vt)?;
    }
    if let Some(DurationSpec::Template(src)) = for_ {
        ctx.templates.check(src)?;
    }
    let cfg = Cfg {
        idx,
        id: trigger_id(t, idx),
        entities: entities.clone(),
        attribute: attribute.clone(),
        for_: for_.clone(),
        kind,
    };
    // Subscribe now, before spawning, so nothing between arm and the first poll is lost.
    let mut rx = ctx.bus.subscribe();
    let mut w = Watcher {
        cfg,
        automation: ctx.automation.clone(),
        clock: ctx.clock.clone(),
        tz: ctx.tz.clone(),
        templates: ctx.templates.clone(),
        tx,
        pending: BTreeMap::new(),
        timers: FuturesUnordered::new(),
        next_generation: 0,
    };
    let cancel = ctx.cancel.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = cancel.cancelled() => break,
                r = rx.recv() => match r {
                    Ok(Event::StateChanged { entity_id, old, new }) => {
                        if w.cfg.entities.iter().any(|e| e == entity_id.as_str()) {
                            w.on_change(old.as_deref(), &new);
                        }
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(n)) => {
                        // Lost events stay lost, as in HA under overload.
                        tracing::warn!(automation = %w.automation, "state trigger lagged; missed {n} events");
                    }
                    Err(RecvError::Closed) => break,
                },
                Some((entity, generation)) = w.timers.next(), if !w.timers.is_empty() => {
                    w.on_timer(&entity, generation);
                }
            }
        }
    });
    Ok(())
}

impl Watcher {
    fn on_change(&mut self, old: Option<&State>, new: &State) {
        let entity = new.entity_id.as_str().to_owned();
        let tracked_old = old.and_then(|o| tracked(o, self.cfg.attribute.as_deref()));
        let tracked_new = tracked(new, self.cfg.attribute.as_deref());
        let value_changed = tracked_old != tracked_new;

        let matched = match &self.cfg.kind {
            Kind::State {
                from,
                to,
                not_from,
                not_to,
            } => {
                // Any filter means only a change of the compared value counts; with none, attribute
                // changes count too (unless an attribute is named, which is then what changes).
                let has_filter = from.is_some()
                    || to.is_some()
                    || !not_from.is_empty()
                    || !not_to.is_empty()
                    || self.cfg.attribute.is_some();
                if self.pending.contains_key(&entity) && !value_changed {
                    return; // attribute-only change: the timer keeps running
                }
                if has_filter && old.is_some() && !value_changed {
                    return;
                }
                state_matches(
                    from.as_deref(),
                    to.as_deref(),
                    not_from,
                    not_to,
                    old.is_some(),
                    tracked_old.as_deref(),
                    tracked_new.as_deref(),
                )
            }
            Kind::Numeric { .. } => {
                let now_matches = self.numeric_matches(new);
                if self.pending.contains_key(&entity) {
                    if !now_matches {
                        self.pending.remove(&entity);
                    }
                    return; // still matching: no crossing, no restart
                }
                // Fire only on the crossing from not matching to matching.
                now_matches && !old.is_some_and(|o| self.numeric_matches(o))
            }
        };

        // A change that does not match cancels any running `for`.
        self.pending.remove(&entity);
        if !matched {
            return;
        }
        let (from_v, to_v) = (tracked_old, tracked_new);
        let summary = format!(
            "{} {}: {} → {}",
            self.cfg.platform(),
            entity,
            from_v.as_deref().unwrap_or("none"),
            to_v.as_deref().unwrap_or("none"),
        );
        let mut vars = json!({
            "platform": self.cfg.platform(),
            "entity_id": entity,
            "from_state": old.map(|o| state_json(o, &self.tz)),
            "to_state": state_json(new, &self.tz),
            "for": Value::Null,
            "attribute": self.cfg.attribute,
            "id": self.cfg.id,
            "idx": self.cfg.idx.to_string(),
            "description": format!("state of {entity}"),
        });
        if let (Kind::Numeric { above, below, .. }, Some(map)) =
            (&self.cfg.kind, vars.as_object_mut())
        {
            map.insert("above".into(), json!(above));
            map.insert("below".into(), json!(below));
        }
        let event = TriggerEvent {
            idx: self.cfg.idx,
            id: self.cfg.id.clone(),
            platform: self.cfg.platform(),
            scheduled: None,
            fired_at: self.clock.now(),
            vars,
            summary,
        };

        let hold = match self.resolve_for(&event.vars) {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!(automation = %self.automation, "state trigger `for`: {e}");
                return;
            }
        };
        match hold {
            Some(d) if !d.is_zero() => {
                let mut event = event;
                if let Some(map) = event.vars.as_object_mut() {
                    map.insert("for".into(), json!(format_duration(d)));
                }
                self.next_generation += 1;
                let generation = self.next_generation;
                let sleep = self.clock.sleep(d);
                let key = entity.clone();
                self.timers.push(Box::pin(async move {
                    sleep.await;
                    (key, generation)
                }));
                self.pending.insert(entity, Pending { generation, event });
            }
            _ => self.send(event),
        }
    }

    fn on_timer(&mut self, entity: &str, generation: u64) {
        // A cancelled or restarted timer leaves a stale entry behind; only the current one fires.
        if self.pending.get(entity).map(|p| p.generation) != Some(generation) {
            return;
        }
        if let Some(mut p) = self.pending.remove(entity) {
            p.event.fired_at = self.clock.now();
            self.send(p.event);
        }
    }

    fn send(&self, event: TriggerEvent) {
        match self.tx.try_send(event) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                tracing::warn!(automation = %self.automation, "runner is behind; dropping a state trigger event");
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    /// The `for` of this match, rendered now if it is a template.
    fn resolve_for(&self, trigger_vars: &Value) -> Result<Option<Duration>, String> {
        match &self.cfg.for_ {
            None => Ok(None),
            Some(DurationSpec::Fixed(d)) => Ok(Some(*d)),
            Some(DurationSpec::Template(src)) => {
                let mut vars = Vars::new();
                vars.set("trigger", trigger_vars.clone());
                let text = self.templates.render_str(src, &vars)?;
                parse_rendered_duration(&text).map(Some)
            }
        }
    }

    /// Whether `s` is a number inside the `above`/`below` bounds.
    fn numeric_matches(&self, s: &State) -> bool {
        let Kind::Numeric {
            value_template,
            above,
            below,
        } = &self.cfg.kind
        else {
            return false;
        };
        let raw = match (value_template, &self.cfg.attribute) {
            (Some(t), _) => {
                let mut vars = Vars::new();
                vars.set("state", state_json(s, &self.tz));
                match self.templates.render_str(t, &vars) {
                    Ok(r) => r,
                    Err(e) => {
                        tracing::warn!(automation = %self.automation, "numeric_state value_template: {e}");
                        return false;
                    }
                }
            }
            (None, Some(attr)) => match s.attributes.get(attr) {
                Some(v) => value_as_string(v),
                None => return false,
            },
            (None, None) => s.state.clone(),
        };
        let Some(n) = raw.trim().parse::<f64>().ok().filter(|n| n.is_finite()) else {
            tracing::debug!(entity = %s.entity_id, value = %raw, "numeric_state trigger: value is not a number");
            return false;
        };
        !(above.is_some_and(|a| n <= a) || below.is_some_and(|b| n >= b))
    }
}

/// The rules of a state trigger for one change. Values are `None` when the entity is new or the
/// attribute is missing.
fn state_matches(
    from: Option<&[Option<String>]>,
    to: Option<&[Option<String>]>,
    not_from: &[String],
    not_to: &[String],
    had_old: bool,
    old_val: Option<&str>,
    new_val: Option<&str>,
) -> bool {
    let item_matches = |list: &[Option<String>], v: Option<&str>| {
        list.iter().any(|i| match i {
            None => true, // `~` matches anything
            Some(s) => v == Some(s.as_str()),
        })
    };
    if let Some(list) = from {
        // A new entity's from value is null, which matches no `from`.
        if !had_old || !item_matches(list, old_val) {
            return false;
        }
    }
    if let Some(list) = to
        && !item_matches(list, new_val)
    {
        return false;
    }
    if old_val.is_some_and(|v| not_from.iter().any(|n| n == v)) {
        return false;
    }
    if new_val.is_some_and(|v| not_to.iter().any(|n| n == v)) {
        return false;
    }
    true
}

/// The compared value: the state, or the named attribute as a string.
fn tracked(s: &State, attribute: Option<&str>) -> Option<String> {
    match attribute {
        None => Some(s.state.clone()),
        Some(a) => s.attributes.get(a).map(value_as_string),
    }
}

/// Strings are taken as they are; everything else as its JSON text.
fn value_as_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A state as a trigger variable, shaped like the one templates see (card T).
fn state_json(s: &State, tz: &TimeZone) -> Value {
    let object_id = s.entity_id.object_id();
    let name = s
        .attributes
        .get("friendly_name")
        .and_then(Value::as_str)
        .unwrap_or(object_id);
    let date = |t: jiff::Timestamp| t.display_with_offset(tz.to_offset(t)).to_string();
    json!({
        "entity_id": s.entity_id.as_str(),
        "state": s.state,
        "attributes": s.attributes,
        "last_changed": date(s.last_changed),
        "last_updated": date(s.last_updated),
        "domain": s.entity_id.domain(),
        "object_id": object_id,
        "name": name,
    })
}

/// `H:MM:SS`, as HA prints a timedelta.
fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// A rendered `for`: `H:MM[:SS]` or seconds (the same reading as condition `for`).
fn parse_rendered_duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let bad = || format!("`{text}` is not a duration");
    if text.contains(':') {
        let parts: Vec<&str> = text.split(':').collect();
        if !(2..=3).contains(&parts.len()) {
            return Err(bad());
        }
        let mut secs = 0.0_f64;
        for p in &parts {
            let n: f64 = p.trim().parse().map_err(|_| bad())?;
            if !n.is_finite() || n < 0.0 {
                return Err(bad());
            }
            secs = secs * 60.0 + n;
        }
        if parts.len() == 2 {
            // H:MM was folded as MM:SS above; scale up to hours and minutes.
            secs *= 60.0;
        }
        return Duration::try_from_secs_f64(secs).map_err(|_| bad());
    }
    let n: f64 = text.parse().map_err(|_| bad())?;
    Duration::try_from_secs_f64(n).map_err(|_| bad())
}

/// Problems with a state or numeric_state trigger's settings.
pub fn validate(t: &Trigger, _location: Option<&Location>) -> Vec<String> {
    let mut problems = Vec::new();
    let entity_id = match t {
        Trigger::State { entity_id, .. } => entity_id,
        Trigger::NumericState {
            entity_id,
            above,
            below,
            ..
        } => {
            if above.is_none() && below.is_none() {
                problems.push("a numeric_state trigger needs `above` or `below`".to_string());
            }
            if above.is_some_and(|a| !a.is_finite()) || below.is_some_and(|b| !b.is_finite()) {
                problems.push("`above` and `below` must be finite numbers".to_string());
            }
            entity_id
        }
        _ => return vec!["not a state trigger".into()],
    };
    if entity_id.is_empty() {
        problems.push("a state trigger needs at least one `entity_id`".to_string());
    }
    for e in entity_id {
        if lar_plugin_api::EntityId::new(e.as_str()).is_err() {
            problems.push(format!("`{e}` is not an entity id like sensor.name"));
        }
    }
    problems
}

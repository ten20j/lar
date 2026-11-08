//! Condition evaluation with HA's rules (card K).

use std::time::Duration;

use jiff::civil::{Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_config::{Condition, DurationSpec};
use lar_core::StateReader;
use lar_plugin_api::State;
use serde_json::{Value, json};

use crate::template::Templates;
use crate::vars::Vars;

/// Everything a condition can look at.
pub struct EvalCtx<'a> {
    /// Current states.
    pub states: &'a dyn StateReader,
    /// For template conditions and `value_template`.
    pub templates: &'a Templates,
    /// The variables visible to templates.
    pub vars: &'a Vars,
    /// The current time.
    pub now: Timestamp,
    /// The home time zone, for `time` conditions.
    pub tz: &'a TimeZone,
}

/// Whether `cond` holds right now. A disabled condition is true.
pub fn evaluate(cond: &Condition, ctx: &EvalCtx) -> Result<bool, String> {
    match cond {
        Condition::State {
            entity_id,
            state,
            attribute,
            for_,
            enabled,
        } => {
            if !enabled {
                return Ok(true);
            }
            let min_for = match for_ {
                Some(spec) => Some(resolve_for(spec, ctx)?),
                None => None,
            };
            for id in entity_id {
                let Some(s) = ctx.states.get(id) else {
                    return Ok(false);
                };
                let current = match attribute {
                    Some(attr) => match s.attributes.get(attr) {
                        Some(v) => value_as_string(v),
                        None => return Ok(false),
                    },
                    None => s.state.clone(),
                };
                if !state.contains(&current) {
                    return Ok(false);
                }
                if let Some(min) = min_for {
                    let held = ctx.now.duration_since(s.last_changed);
                    if held < min {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        }
        Condition::NumericState {
            entity_id,
            attribute,
            value_template,
            above,
            below,
            enabled,
        } => {
            if !enabled {
                return Ok(true);
            }
            if above.is_none() && below.is_none() {
                return Ok(false);
            }
            for id in entity_id {
                let Some(s) = ctx.states.get(id) else {
                    return Ok(false);
                };
                let raw = match (value_template, attribute) {
                    (Some(t), _) => {
                        let mut vars = ctx.vars.clone();
                        vars.set("state", state_value(&s));
                        ctx.templates.render_str(t, &vars)?
                    }
                    (None, Some(attr)) => match s.attributes.get(attr) {
                        Some(v) => value_as_string(v),
                        None => return Ok(false),
                    },
                    (None, None) => s.state.clone(),
                };
                let Some(n) = raw.trim().parse::<f64>().ok().filter(|n| n.is_finite()) else {
                    tracing::debug!(entity = %id, value = %raw, "numeric_state: value is not a number");
                    return Ok(false);
                };
                if above.is_some_and(|a| n <= a) || below.is_some_and(|b| n >= b) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Condition::Template {
            value_template,
            enabled,
        } => {
            if !enabled {
                return Ok(true);
            }
            ctx.templates.eval_bool(value_template, ctx.vars)
        }
        Condition::Time {
            after,
            before,
            weekday,
            enabled,
        } => {
            if !enabled {
                return Ok(true);
            }
            let after = after.as_deref().map(parse_time).transpose()?;
            let before = before.as_deref().map(parse_time).transpose()?;
            let local = ctx.now.to_zoned(ctx.tz.clone());
            if !weekday.is_empty() {
                let today = local.weekday();
                let mut ok = false;
                for w in weekday {
                    ok |= parse_weekday(w)? == today;
                }
                if !ok {
                    return Ok(false);
                }
            }
            let t = local.time();
            Ok(match (after, before) {
                (None, None) => true,
                (Some(a), None) => t >= a,
                (None, Some(b)) => t < b,
                // A window that wraps midnight (HA's rule).
                (Some(a), Some(b)) if a > b => t >= a || t < b,
                (Some(a), Some(b)) => t >= a && t < b,
            })
        }
        Condition::And {
            conditions,
            enabled,
        } => {
            if !enabled {
                return Ok(true);
            }
            evaluate_all(conditions, ctx)
        }
        Condition::Or {
            conditions,
            enabled,
        } => {
            if !enabled {
                return Ok(true);
            }
            for c in conditions {
                if evaluate(c, ctx)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Condition::Not {
            conditions,
            enabled,
        } => {
            if !enabled {
                return Ok(true);
            }
            for c in conditions {
                if evaluate(c, ctx)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }
}

/// AND over `conds`; disabled ones count as true.
pub fn evaluate_all(conds: &[Condition], ctx: &EvalCtx) -> Result<bool, String> {
    for c in conds {
        if !evaluate(c, ctx)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Problems with a condition's settings (bad templates, bad times), one message each.
pub fn validate(cond: &Condition, templates: &Templates) -> Vec<String> {
    let mut out = Vec::new();
    fn check(out: &mut Vec<String>, templates: &Templates, what: &str, src: &str) {
        if let Err(e) = templates.check(src) {
            out.push(format!("{what}: {e}"));
        }
    }
    match cond {
        Condition::State { for_, .. } => {
            if let Some(DurationSpec::Template(t)) = for_ {
                check(&mut out, templates, "state condition `for`", t);
            }
        }
        Condition::NumericState {
            value_template,
            above,
            below,
            ..
        } => {
            if above.is_none() && below.is_none() {
                out.push("numeric_state condition needs `above` or `below`".to_owned());
            }
            if let Some(t) = value_template {
                check(&mut out, templates, "numeric_state value_template", t);
            }
        }
        Condition::Template { value_template, .. } => {
            check(&mut out, templates, "template condition", value_template)
        }
        Condition::Time {
            after,
            before,
            weekday,
            ..
        } => {
            for (name, v) in [("after", after), ("before", before)] {
                if let Some(Err(e)) = v.as_deref().map(parse_time) {
                    out.push(format!("time condition `{name}`: {e}"));
                }
            }
            for w in weekday {
                if let Err(e) = parse_weekday(w) {
                    out.push(format!("time condition `weekday`: {e}"));
                }
            }
        }
        Condition::And { conditions, .. }
        | Condition::Or { conditions, .. }
        | Condition::Not { conditions, .. } => {
            for c in conditions {
                out.extend(validate(c, templates));
            }
        }
    }
    out
}

/// HA compares attribute values as strings; strings are taken as they are.
fn value_as_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The `state` variable of a `value_template`, shaped like HA's state object.
fn state_value(s: &State) -> Value {
    json!({
        "entity_id": s.entity_id.to_string(),
        "state": s.state,
        "attributes": s.attributes,
        "last_changed": s.last_changed.to_string(),
        "last_updated": s.last_updated.to_string(),
    })
}

/// A fixed `for`, or a rendered one read as `H:MM[:SS]` or seconds.
fn resolve_for(spec: &DurationSpec, ctx: &EvalCtx) -> Result<SignedDuration, String> {
    let d: Duration = match spec {
        DurationSpec::Fixed(d) => *d,
        DurationSpec::Template(t) => {
            let text = ctx.templates.render_str(t, ctx.vars)?;
            parse_rendered_duration(&text)?
        }
    };
    SignedDuration::try_from(d).map_err(|e| e.to_string())
}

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
            // HH:MM was parsed as MM:SS above; scale up to hours and minutes.
            secs *= 60.0;
        }
        return Duration::try_from_secs_f64(secs).map_err(|_| bad());
    }
    let n: f64 = text.parse().map_err(|_| bad())?;
    Duration::try_from_secs_f64(n).map_err(|_| bad())
}

/// `HH:MM` or `HH:MM:SS`.
fn parse_time(s: &str) -> Result<Time, String> {
    let bad = || format!("`{s}` is not a time like 22:00 or 22:00:30");
    let parts: Vec<&str> = s.trim().split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return Err(bad());
    }
    let num = |p: &str| p.parse::<i8>().map_err(|_| bad());
    let h = num(parts[0])?;
    let m = num(parts[1])?;
    let sec = parts.get(2).map_or(Ok(0), |p| num(p))?;
    Time::new(h, m, sec, 0).map_err(|_| bad())
}

/// `mon`..`sun`, case-insensitive; full names are accepted by their first three letters.
fn parse_weekday(s: &str) -> Result<Weekday, String> {
    let lower = s.trim().to_lowercase();
    let short = lower.get(..3).unwrap_or(&lower);
    Ok(match short {
        "mon" => Weekday::Monday,
        "tue" => Weekday::Tuesday,
        "wed" => Weekday::Wednesday,
        "thu" => Weekday::Thursday,
        "fri" => Weekday::Friday,
        "sat" => Weekday::Saturday,
        "sun" => Weekday::Sunday,
        _ => return Err(format!("`{s}` is not a weekday (mon..sun)")),
    })
}

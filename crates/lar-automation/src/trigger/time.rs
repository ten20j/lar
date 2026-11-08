//! `trigger: time`: one watcher over all the trigger's `at` times and weekdays.
//!
//! The watcher reports each deadline with `scheduled` and `fired_at`; the runner decides whether
//! a late fire still runs. At arm time it also replays the latest deadline missed while Lar was
//! down, using the runner's `lar/last_fire/<automation>` record.

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_config::Trigger;
use serde_json::json;
use tokio::sync::mpsc;

use super::timer::timer_loop;
use super::{ArmCtx, Location, NextSlot, TriggerEvent, trigger_id};
use crate::schedule::{DailyAt, next_fire};

/// How far back catch-up looks, so a long-dead `last_fire` does not mean a long walk.
const CATCH_UP_WINDOW_DAYS: i64 = 8;

fn specs(at: &[String], weekday: &[String]) -> Result<Vec<DailyAt>, String> {
    if at.is_empty() {
        return Err("a time trigger needs at least one `at`".into());
    }
    at.iter()
        .map(|a| DailyAt::parse(a, weekday).map_err(|e| e.to_string()))
        .collect()
}

/// The earliest deadline of any spec strictly after `after`.
fn next_after(specs: &[DailyAt], tz: &TimeZone, after: Timestamp) -> Timestamp {
    specs
        .iter()
        .map(|s| next_fire(s, tz, after))
        .min()
        .unwrap_or(Timestamp::MAX)
}

/// The latest deadline `d` with `last_fire < d <= now`, if any.
fn latest_missed(
    specs: &[DailyAt],
    tz: &TimeZone,
    last_fire: Timestamp,
    now: Timestamp,
) -> Option<Timestamp> {
    let floor = now
        .checked_sub(SignedDuration::from_hours(24 * CATCH_UP_WINDOW_DAYS))
        .unwrap_or(now);
    let mut cur = last_fire.max(floor);
    let mut latest = None;
    // Bounded: 8 days of at most a few deadlines per `at`; the cap only guards against a bug.
    for _ in 0..10_000 {
        let d = next_after(specs, tz, cur);
        if d > now || d == Timestamp::MAX {
            break;
        }
        latest = Some(d);
        cur = d;
    }
    latest
}

fn event(
    t: &Trigger,
    idx: usize,
    tz: &TimeZone,
    scheduled: Timestamp,
    fired_at: Timestamp,
) -> TriggerEvent {
    let id = trigger_id(t, idx);
    let local_now = fired_at
        .display_with_offset(tz.to_offset(fired_at))
        .to_string();
    let at = tz.to_datetime(scheduled).strftime("%H:%M:%S").to_string();
    TriggerEvent {
        idx,
        vars: json!({
            "platform": "time",
            "now": local_now,
            "id": id,
            "idx": idx.to_string(),
            "description": "time",
        }),
        id,
        platform: "time",
        scheduled: Some(scheduled),
        fired_at,
        summary: format!("time {at}"),
    }
}

/// Arms a `Trigger::Time`: one watcher over all its `at` times and weekdays.
pub async fn arm(
    t: &Trigger,
    idx: usize,
    ctx: &ArmCtx,
    tx: mpsc::Sender<TriggerEvent>,
    next: NextSlot,
) -> Result<(), String> {
    let Trigger::Time { at, weekday, .. } = t else {
        return Err("not a time trigger".into());
    };
    let specs = specs(at, weekday)?;
    let tz = ctx.tz.clone();
    let now = ctx.clock.now();

    // A missing or unreadable record sends nothing: better one missed fire than a wrong one.
    let key = format!("lar/last_fire/{}", ctx.automation);
    let last_fire = match ctx.kv.get(&key).await {
        Ok(Some(bytes)) => match std::str::from_utf8(&bytes)
            .map_err(|e| e.to_string())
            .and_then(|s| s.trim().parse::<Timestamp>().map_err(|e| e.to_string()))
        {
            Ok(ts) => Some(ts),
            Err(e) => {
                tracing::warn!(automation = %ctx.automation, "ignoring bad {key}: {e}");
                None
            }
        },
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(automation = %ctx.automation, "cannot read {key}: {e}");
            None
        }
    };
    let catch_up = last_fire.and_then(|lf| latest_missed(&specs, &tz, lf, now));

    let first = next_after(&specs, &tz, now);
    next.set(Some(first));

    let trigger = t.clone();
    let clock = ctx.clock.clone();
    let cancel = ctx.cancel.clone();
    tokio::spawn(async move {
        let send = |ev: TriggerEvent| {
            let tx = tx.clone();
            let cancel = cancel.clone();
            async move {
                // Don't hang on a stalled runner past shutdown.
                tokio::select! {
                    () = cancel.cancelled() => {}
                    _ = tx.send(ev) => {}
                }
            }
        };
        if let Some(d) = catch_up {
            send(event(&trigger, idx, &tz, d, now)).await;
        }
        timer_loop(
            clock,
            cancel.clone(),
            first,
            next,
            |after| next_after(&specs, &tz, after),
            |scheduled, fired_at| send(event(&trigger, idx, &tz, scheduled, fired_at)),
        )
        .await;
    });
    Ok(())
}

/// Problems with a `Trigger::Time`'s `at` and `weekday` values.
pub fn validate(t: &Trigger, _location: Option<&Location>) -> Vec<String> {
    let Trigger::Time { at, weekday, .. } = t else {
        return vec!["not a time trigger".into()];
    };
    let mut problems = Vec::new();
    if at.is_empty() {
        problems.push("a time trigger needs at least one `at`".to_string());
    }
    for a in at {
        if let Err(e) = DailyAt::parse(a, &[]) {
            problems.push(e.to_string());
        }
    }
    for w in weekday {
        if let Err(e) = DailyAt::parse("0:00", std::slice::from_ref(w)) {
            problems.push(e.to_string());
        }
    }
    problems
}

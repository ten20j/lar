//! The timer loop, moved out of Phase 0's runner as plain code. Card S2 finishes it: it adds the
//! `lar/last_fire/<automation>` deadline in the kv store, so a restart can tell a missed fire
//! from one that already ran, and wires it to `time::arm`.
//!
//! Phase 0 tests for this logic are in `tests/runner.rs`, ignored until card R; S2 may move the
//! ones that belong to the timer into `tests/trigger_time.rs`.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lar_core::Clock;
use tokio_util::sync::CancellationToken;

use super::NextSlot;

/// The longest the timer loop sleeps before re-reading the wall clock.
pub const MAX_SLEEP: Duration = Duration::from_secs(5 * 60);
/// How long after its deadline a run may still start. Later than this it is `missed`.
/// The default for `lar.catch_up`.
pub const CATCH_UP: Duration = Duration::from_secs(30 * 60);

/// What the loop woke up for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// The deadline passed no more than `catch_up` ago: run now. `late` is how long ago.
    Due {
        /// The deadline this wake belongs to.
        deadline: Timestamp,
        /// How far past the deadline the wall clock is.
        late: Duration,
    },
    /// The wall clock jumped, or the host slept, past `catch_up`: record a miss, don't run.
    Missed {
        /// The deadline this wake belongs to.
        deadline: Timestamp,
        /// How far past the deadline the wall clock is.
        late: Duration,
    },
}

fn to_std(d: jiff::SignedDuration) -> Duration {
    Duration::try_from(d).unwrap_or(Duration::ZERO)
}

/// Sleeps until `deadline` on the wall clock, re-reading it at least every [`MAX_SLEEP`] so that a
/// clock step or a suspended host is noticed. Returns false if `cancel` fired first.
pub async fn sleep_until(
    clock: &dyn Clock,
    cancel: &CancellationToken,
    deadline: Timestamp,
) -> bool {
    loop {
        let now = clock.now();
        if now >= deadline {
            return true;
        }
        let wait = to_std(deadline.duration_since(now)).min(MAX_SLEEP);
        tokio::select! {
            () = cancel.cancelled() => return false,
            () = clock.sleep(wait) => {}
        }
    }
}

/// Fires `on_wake` at `deadline`, then at each deadline `next_after` returns, until cancelled.
/// `next_after(t)` must give the earliest deadline strictly after `t`.
/// `next` always holds the deadline being waited for.
pub async fn timer_loop(
    clock: Arc<dyn Clock>,
    cancel: CancellationToken,
    catch_up: Duration,
    mut deadline: Timestamp,
    next: NextSlot,
    next_after: impl Fn(Timestamp) -> Timestamp,
    mut on_wake: impl FnMut(Wake),
) {
    loop {
        next.set(Some(deadline));
        if !sleep_until(&*clock, &cancel, deadline).await {
            return;
        }
        let late = to_std(clock.now().duration_since(deadline));
        on_wake(if late > catch_up {
            Wake::Missed { deadline, late }
        } else {
            Wake::Due { deadline, late }
        });
        // Strictly after both now and this deadline: never twice for one deadline.
        deadline = next_after(clock.now().max(deadline));
    }
}

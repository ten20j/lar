//! The timer loop shared by timed triggers. It re-reads the wall clock at least every
//! [`MAX_SLEEP`], so a clock step or a suspended host is noticed, and reports every deadline
//! exactly once. It does not judge lateness: the runner does.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lar_core::Clock;
use tokio_util::sync::CancellationToken;

use super::NextSlot;

/// The longest the timer loop sleeps before re-reading the wall clock.
pub const MAX_SLEEP: Duration = Duration::from_secs(5 * 60);
/// The default for `lar.catch_up`: how long after its deadline a run may still start. The runner
/// (card R) applies it; the triggers only report `scheduled` and `fired_at`.
pub const CATCH_UP: Duration = Duration::from_secs(30 * 60);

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

/// Calls `on_fire(deadline, fired_at)` once the wall clock reaches `deadline`, then does the same
/// for each deadline `next_after` returns, until cancelled. `next_after(t)` must give the earliest
/// deadline strictly after `t`. `next` always holds the deadline being waited for.
///
/// How late a fire is (`fired_at - deadline`) is the caller's business; this loop only guarantees
/// one call per deadline.
pub async fn timer_loop<F: Future<Output = ()>>(
    clock: Arc<dyn Clock>,
    cancel: CancellationToken,
    mut deadline: Timestamp,
    next: NextSlot,
    next_after: impl Fn(Timestamp) -> Timestamp,
    mut on_fire: impl FnMut(Timestamp, Timestamp) -> F,
) {
    loop {
        next.set(Some(deadline));
        if !sleep_until(&*clock, &cancel, deadline).await {
            return;
        }
        let fired_at = clock.now();
        on_fire(deadline, fired_at).await;
        // Strictly after both now and this deadline: never twice for one deadline.
        deadline = next_after(clock.now().max(deadline).max(fired_at));
    }
}

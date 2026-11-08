//! Condition evaluation with HA's rules. Stub: card K fills this in.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_config::Condition;
use lar_core::StateReader;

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
pub fn evaluate(_cond: &Condition, _ctx: &EvalCtx) -> Result<bool, String> {
    todo!("card K")
}

/// AND over `conds`; disabled ones count as true.
pub fn evaluate_all(_conds: &[Condition], _ctx: &EvalCtx) -> Result<bool, String> {
    todo!("card K")
}

/// Problems with a condition's settings (bad templates, bad times), one message each.
pub fn validate(_cond: &Condition, _templates: &Templates) -> Vec<String> {
    todo!("card K")
}

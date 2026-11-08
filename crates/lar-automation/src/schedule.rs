//! DST-safe schedule math. Stub: card B1 implements it.

/// Why a time trigger could not be parsed. Stub: card B1 replaces it.
#[derive(Debug, thiserror::Error)]
pub enum ScheduleError {
    /// Placeholder variant.
    #[error("{0}")]
    Other(String),
}

/// A daily trigger: a local time on some weekdays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyAt {
    /// The local time of day.
    pub time: jiff::civil::Time,
    /// Allowed weekdays; empty = every day.
    pub weekdays: Vec<jiff::civil::Weekday>,
}

impl DailyAt {
    /// Parses `H:MM`, `HH:MM` or `HH:MM:SS` and HA weekday names (`mon` ... `sun`).
    pub fn parse(_at: &str, _weekday: &[String]) -> Result<Self, ScheduleError> {
        todo!("card B1")
    }
}

/// Earliest instant strictly after `after` when the local clock in `tz` reads `time` on an allowed weekday.
pub fn next_fire(
    _spec: &DailyAt,
    _tz: &jiff::tz::TimeZone,
    _after: jiff::Timestamp,
) -> jiff::Timestamp {
    todo!("card B1")
}

//! DST-safe schedule math.

use jiff::civil::{Time, Weekday};

/// Why a time trigger could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScheduleError {
    /// The `at` string is not `H:MM`, `HH:MM` or `HH:MM:SS` with in-range fields.
    #[error("invalid time of day {0:?}: expected H:MM, HH:MM or HH:MM:SS")]
    BadTime(String),
    /// A weekday name is not one of `mon` ... `sun`.
    #[error("invalid weekday {0:?}: expected one of mon, tue, wed, thu, fri, sat, sun")]
    BadWeekday(String),
}

/// A daily trigger: a local time on some weekdays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyAt {
    /// The local time of day.
    pub time: Time,
    /// Allowed weekdays; empty = every day.
    pub weekdays: Vec<Weekday>,
}

/// Parses a field of `min_len..=max_len` ASCII digits whose value is at most `max`.
fn digits(s: &str, min_len: usize, max_len: usize, max: i8) -> Option<i8> {
    if s.len() < min_len || s.len() > max_len || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: i8 = s.parse().ok()?;
    (n <= max).then_some(n)
}

fn parse_time(at: &str) -> Option<Time> {
    let mut parts = at.split(':');
    let h = digits(parts.next()?, 1, 2, 23)?;
    let m = digits(parts.next()?, 2, 2, 59)?;
    let s = match parts.next() {
        Some(s) => digits(s, 2, 2, 59)?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Time::new(h, m, s, 0).ok()
}

fn parse_weekday(w: &str) -> Option<Weekday> {
    Some(match w {
        "mon" => Weekday::Monday,
        "tue" => Weekday::Tuesday,
        "wed" => Weekday::Wednesday,
        "thu" => Weekday::Thursday,
        "fri" => Weekday::Friday,
        "sat" => Weekday::Saturday,
        "sun" => Weekday::Sunday,
        _ => return None,
    })
}

impl DailyAt {
    /// Parses `H:MM`, `HH:MM` or `HH:MM:SS` and HA weekday names (`mon` ... `sun`).
    pub fn parse(at: &str, weekday: &[String]) -> Result<Self, ScheduleError> {
        let time = parse_time(at).ok_or_else(|| ScheduleError::BadTime(at.to_string()))?;
        let mut weekdays = Vec::new();
        for w in weekday {
            let d = parse_weekday(w).ok_or_else(|| ScheduleError::BadWeekday(w.clone()))?;
            if !weekdays.contains(&d) {
                weekdays.push(d);
            }
        }
        Ok(Self { time, weekdays })
    }
}

/// Earliest instant strictly after `after` when the local clock in `tz` reads `time` on an allowed weekday.
///
/// Uses jiff's "compatible" disambiguation: a time in a spring-forward gap fires once,
/// shifted forward by the gap; a time in a fall-back fold fires once, at its first occurrence.
pub fn next_fire(
    spec: &DailyAt,
    tz: &jiff::tz::TimeZone,
    after: jiff::Timestamp,
) -> jiff::Timestamp {
    let mut date = tz.to_datetime(after).date();
    // Why 8 is safe: weekdays repeat every 7 days, so some date among 7 consecutive ones is
    // allowed, and compatible disambiguation gives every date+time exactly one instant. Only
    // the first date's candidate can be <= `after`; the next allowed date (within 7 more days)
    // is always later, so 8 consecutive dates always contain the answer.
    for _ in 0..8 {
        let allowed = spec.weekdays.is_empty() || spec.weekdays.contains(&date.weekday());
        let candidate = tz
            .to_ambiguous_timestamp(date.to_datetime(spec.time))
            .compatible();
        match candidate {
            Ok(ts) if allowed && ts > after => return ts,
            _ => {}
        }
        match date.tomorrow() {
            Ok(d) => date = d,
            Err(_) => break,
        }
    }
    // Only reachable at the end of jiff's supported range (year 9999); nothing fires later.
    jiff::Timestamp::MAX
}

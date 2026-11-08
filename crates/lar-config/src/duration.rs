//! Parsing of HA's duration spellings (`"00:02:00"`, `"01:30"`, seconds, `{minutes: 2}`).
//!
//! One visitor serves three callers: [`fixed`] (plain durations such as `catch_up`), the
//! `DurationSpec` of triggers and steps (which may also be a template), and sun `offset`s (which
//! may be negative). Every error quotes the offending value.

use std::fmt;
use std::time::Duration;

use jiff::SignedDuration;
use serde::Deserialize;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, Visitor};

use crate::model::DurationSpec;

/// Larger than any sensible wait; keeps the arithmetic far from overflow.
const MAX_SECS: f64 = 1.0e11;

const HELP: &str = "expected \"HH:MM:SS\", \"HH:MM\", seconds, or a map such as {minutes: 2}";

/// `deserialize_with` for fixed durations that cannot be templates (`catch_up`, `plugin_down_after`).
pub fn fixed<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let parsed = deserializer.deserialize_any(DurVisitor {
        template: false,
        negative: false,
    })?;
    match parsed {
        Parsed::Fixed(d) => Duration::try_from(d).map_err(de::Error::custom),
        Parsed::Template(t) => Err(de::Error::custom(format!(
            "templates aren't allowed here: {t:?}"
        ))),
    }
}

/// Reads a `DurationSpec`: a fixed duration or a template string.
pub(crate) fn spec<'de, D: Deserializer<'de>>(deserializer: D) -> Result<DurationSpec, D::Error> {
    let parsed = deserializer.deserialize_any(DurVisitor {
        template: true,
        negative: false,
    })?;
    match parsed {
        Parsed::Fixed(d) => Duration::try_from(d)
            .map(DurationSpec::Fixed)
            .map_err(de::Error::custom),
        Parsed::Template(t) => Ok(DurationSpec::Template(t)),
    }
}

/// A sun-trigger offset: like a fixed duration, but a leading `-` is allowed.
pub(crate) struct Offset(pub SignedDuration);

impl<'de> Deserialize<'de> for Offset {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let parsed = deserializer.deserialize_any(DurVisitor {
            template: false,
            negative: true,
        })?;
        match parsed {
            Parsed::Fixed(d) => Ok(Offset(d)),
            Parsed::Template(t) => Err(de::Error::custom(format!(
                "templates aren't allowed here: {t:?}"
            ))),
        }
    }
}

enum Parsed {
    Fixed(SignedDuration),
    Template(String),
}

struct DurVisitor {
    template: bool,
    negative: bool,
}

impl DurVisitor {
    fn finish<E: de::Error>(&self, d: SignedDuration, shown: &str) -> Result<Parsed, E> {
        if d.is_negative() && !self.negative {
            return Err(E::custom(format!(
                "negative duration {shown}: only a sun `offset` may be negative"
            )));
        }
        Ok(Parsed::Fixed(d))
    }
}

impl<'de> Visitor<'de> for DurVisitor {
    type Value = Parsed;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(HELP)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Parsed, E> {
        if v.contains("{{") || v.contains("{%") {
            return if self.template {
                Ok(Parsed::Template(v.to_string()))
            } else {
                Err(E::custom(format!("templates aren't allowed here: {v:?}")))
            };
        }
        match parse_text(v) {
            Some(d) => self.finish(d, &format!("{v:?}")),
            None => Err(E::custom(format!("invalid duration {v:?}: {HELP}"))),
        }
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Parsed, E> {
        self.visit_f64(v as f64)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Parsed, E> {
        self.visit_f64(v as f64)
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Parsed, E> {
        match from_secs(v) {
            Some(d) => self.finish(d, &v.to_string()),
            None => Err(E::custom(format!("invalid duration {v}: {HELP}"))),
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Parsed, A::Error> {
        let mut total = 0.0;
        while let Some(unit) = map.next_key_seed(UnitSeed)? {
            total += unit * map.next_value::<Component>()?.0;
        }
        match from_secs(total) {
            Some(d) => self.finish(d, &total.to_string()),
            None => Err(de::Error::custom(format!(
                "invalid duration of {total} seconds: {HELP}"
            ))),
        }
    }
}

/// A map key naming a unit; yields the unit's length in seconds.
struct UnitSeed;

impl<'de> DeserializeSeed<'de> for UnitSeed {
    type Value = f64;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<f64, D::Error> {
        let key = String::deserialize(deserializer)?;
        match key.as_str() {
            "days" => Ok(86_400.0),
            "hours" => Ok(3_600.0),
            "minutes" => Ok(60.0),
            "seconds" => Ok(1.0),
            "milliseconds" => Ok(0.001),
            _ => Err(de::Error::custom(format!(
                "unknown duration key {key:?} (expected days, hours, minutes, seconds, milliseconds)"
            ))),
        }
    }
}

/// One number in a duration map.
struct Component(f64);

impl<'de> Deserialize<'de> for Component {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Component;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a number")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Component, E> {
                Ok(Component(v as f64))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Component, E> {
                Ok(Component(v as f64))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Component, E> {
                Ok(Component(v))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Component, E> {
                Err(E::custom(format!(
                    "invalid duration component {v:?}: expected a number"
                )))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// Seconds (possibly fractional or negative) to a duration; `None` when not finite or absurdly large.
fn from_secs(secs: f64) -> Option<SignedDuration> {
    if !secs.is_finite() || secs.abs() > MAX_SECS {
        return None;
    }
    let whole = secs.trunc();
    let nanos = ((secs - whole) * 1e9).round();
    Some(SignedDuration::new(whole as i64, nanos as i32))
}

/// `[-]SS[.f]`, `[-]HH:MM` or `[-]HH:MM:SS[.f]`. Digits only, so `inf`, `1e3` and `0x10` are out.
fn parse_text(text: &str) -> Option<SignedDuration> {
    let t = text.trim();
    let (negative, body) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let parts: Vec<&str> = body.split(':').collect();
    let (last, lead) = parts.split_last()?;
    if lead.len() > 2 {
        return None;
    }
    let whole = |s: &str| -> Option<i64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || s.len() > 11 {
            return None;
        }
        s.parse().ok()
    };
    let mut secs: i64 = 0;
    let mut nanos: i32 = 0;
    // Two parts is HH:MM (HA's reading); three is HH:MM:SS; one is plain seconds.
    let (units, last_is_seconds): (&[i64], bool) = match lead.len() {
        0 => (&[], true),
        1 => (&[3600], false),
        _ => (&[3600, 60], true),
    };
    for (s, unit) in lead.iter().zip(units) {
        secs += whole(s)? * unit;
    }
    if last_is_seconds {
        let (int, frac) = match last.split_once('.') {
            Some((i, f)) => (i, f),
            None => (*last, ""),
        };
        if int.is_empty() && frac.is_empty() {
            return None;
        }
        secs += if int.is_empty() { 0 } else { whole(int)? };
        if !frac.is_empty() {
            if !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let digits: String = frac.chars().take(9).collect();
            nanos = format!("{digits:0<9}").parse().ok()?;
        }
    } else {
        secs += whole(last)? * 60;
    }
    if secs as f64 > MAX_SECS {
        return None;
    }
    let d = SignedDuration::new(secs, nanos);
    Some(if negative { -d } else { d })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct W {
        d: DurationSpec,
    }

    /// Wrapped in a map so that errors carry a line.
    fn spec_of(yaml: &str) -> Result<DurationSpec, String> {
        serde_saphyr::from_str::<W>(&format!("d: {yaml}\n"))
            .map(|w| w.d)
            .map_err(|e| e.to_string())
    }

    fn secs(yaml: &str) -> f64 {
        match spec_of(yaml) {
            Ok(DurationSpec::Fixed(d)) => d.as_secs_f64(),
            other => panic!("{yaml}: {other:?}"),
        }
    }

    #[test]
    fn accepted_spellings() {
        assert_eq!(secs("\"00:02:00\""), 120.0);
        assert_eq!(secs("00:02:00"), 120.0);
        assert_eq!(secs("\"01:30\""), 5400.0);
        assert_eq!(secs("\"1:02:03.5\""), 3723.5);
        assert_eq!(secs("90"), 90.0);
        assert_eq!(secs("1.5"), 1.5);
        assert_eq!(secs("\"90\""), 90.0);
        assert_eq!(secs("{minutes: 2}"), 120.0);
        assert_eq!(
            secs("{days: 1, hours: 1, minutes: 1, seconds: 1, milliseconds: 500}"),
            90_061.5
        );
        assert_eq!(secs("0"), 0.0);
    }

    #[test]
    fn templates_only_where_allowed() {
        assert_eq!(
            spec_of("\"{{ 5 }}\"").unwrap(),
            DurationSpec::Template("{{ 5 }}".into())
        );
        #[derive(Deserialize, Debug)]
        struct W {
            #[serde(deserialize_with = "fixed")]
            #[allow(dead_code)]
            d: Duration,
        }
        let e = serde_saphyr::from_str::<W>("d: \"{{ 5 }}\"\n").unwrap_err();
        assert!(e.to_string().contains("{{ 5 }}"), "{e}");
        assert_eq!(e.location().map(|l| l.line()), Some(1));
        let ok = serde_saphyr::from_str::<W>("d: 00:00:05\n").unwrap();
        assert_eq!(ok.d, Duration::from_secs(5));
    }

    #[test]
    fn offsets_may_be_negative() {
        #[derive(Deserialize)]
        struct W {
            o: Offset,
        }
        for (y, want) in [
            ("o: \"-3600\"\n", -3600),
            ("o: \"-01:00:00\"\n", -3600),
            ("o: -3600\n", -3600),
            ("o: \"+00:30:00\"\n", 1800),
        ] {
            let w = serde_saphyr::from_str::<W>(y).unwrap();
            assert_eq!(w.o.0, SignedDuration::from_secs(want), "{y}");
        }
    }

    #[test]
    fn rejected_spellings_quote_the_value() {
        for (y, quoted) in [
            ("abc", "abc"),
            ("\"1:2:3:4\"", "1:2:3:4"),
            ("{weeks: 1}", "weeks"),
            ("{minutes: x}", "\"x\""),
            ("-5", "-5"),
            ("\"-01:00:00\"", "-01:00:00"),
            ("\"inf\"", "inf"),
            ("\"1e3\"", "1e3"),
            ("\"\"", "\"\""),
            ("\"1.2.3\"", "1.2.3"),
            ("\"-\"", "\"-\""),
        ] {
            let e = spec_of(y).unwrap_err();
            assert!(e.contains(quoted), "{y}: {e}");
            assert!(e.contains("line 1"), "{y}: {e}");
        }
    }
}

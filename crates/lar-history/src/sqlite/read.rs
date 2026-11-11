//! Reads: series, readings, charts, periods, statistics, status (Phase 3 plan section 5.8).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use jiff::{Timestamp, civil::Date};
use rusqlite::{OptionalExtension, params};

use super::SqliteHistory;
use crate::chart::{self, Source};
use crate::codec::{self, Sample};
use crate::{
    Chart, ChartData, ChartQuery, HistoryError, HistoryStatus, MAX_PERIOD_ROWS, Period,
    PeriodQuery, PeriodState, ReadingRow, ReadingsPage, ReadingsQuery, Recorded, SeriesInfo,
    SeriesKey, SeriesKind, Stat, StatsQuery, hour_of,
};

const HOUR_MS: i64 = 3_600_000;

/// One row of `series` with what a query needs to know about it.
#[derive(Clone, Debug)]
struct SeriesRow {
    id: i64,
    info: SeriesInfo,
    /// Milliseconds, like `info.raw_since`.
    raw_since_ms: Option<i64>,
}

/// `id, kind, unit, first_ms, last_ms`.
type SeriesCols = (i64, i64, String, Option<i64>, Option<i64>);

type Points = Vec<(i64, Sample)>;

fn ts(ms: i64) -> Result<Timestamp, HistoryError> {
    Timestamp::from_millisecond(ms)
        .map_err(|e| HistoryError::Corrupt(format!("timestamp {ms} out of range: {e}")))
}

fn ts_s(s: i64) -> Result<Timestamp, HistoryError> {
    Timestamp::from_second(s)
        .map_err(|e| HistoryError::Corrupt(format!("timestamp {s} out of range: {e}")))
}

fn corrupt(e: codec::CodecError) -> HistoryError {
    HistoryError::Corrupt(format!("bad block: {e}"))
}

fn recorded(s: &Sample) -> Recorded {
    s.value().map_or(Recorded::Gap, Recorded::Num)
}

fn stat_from(start_s: i64, mean: f64, min: f64, max: f64, secs: f64) -> Result<Stat, HistoryError> {
    Ok(Stat {
        start: ts_s(start_s)?,
        mean,
        min,
        max,
        secs,
    })
}

impl SqliteHistory {
    // ---- shared helpers ----

    /// Every series of the entity, oldest first (by first data, then by id).
    fn series_rows(&mut self, entity_id: &str) -> Result<Vec<SeriesRow>, HistoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, unit, first_ms, last_ms FROM series WHERE entity_id = ?1 ORDER BY id",
        )?;
        let raw: Vec<SeriesCols> = stmt
            .query_map([entity_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;
        drop(stmt);
        let mut out = Vec::with_capacity(raw.len());
        for (id, kind, unit, first_ms, last_ms) in raw {
            let kind = if kind == 0 {
                SeriesKind::Numeric
            } else {
                SeriesKind::Text
            };
            let raw_since_ms = self.raw_since(id, kind)?;
            let stat_first: Option<i64> = self.conn.query_row(
                "SELECT MIN(m) FROM (
                   SELECT MIN(start_s) * 1000 AS m FROM stats_hour WHERE series_id = ?1
                   UNION ALL SELECT MIN(start_s) * 1000 FROM stats_5m WHERE series_id = ?1
                   UNION ALL SELECT MIN(start_s) * 1000 FROM stats_staging WHERE series_id = ?1)",
                [id],
                |r| r.get(0),
            )?;
            let has_stats: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM stats_hour WHERE series_id = ?1)
                     OR EXISTS (SELECT 1 FROM stats_5m WHERE series_id = ?1)
                     OR EXISTS (SELECT 1 FROM stats_staging WHERE series_id = ?1)",
                [id],
                |r| r.get(0),
            )?;
            let first_ms = [first_ms, stat_first, raw_since_ms]
                .into_iter()
                .flatten()
                .min();
            let info = SeriesInfo {
                key: SeriesKey {
                    entity_id: entity_id.to_owned(),
                    kind,
                    unit,
                },
                first: first_ms.map(ts).transpose()?,
                last: last_ms.map(ts).transpose()?,
                raw_since: raw_since_ms.map(ts).transpose()?,
                has_stats,
            };
            out.push(SeriesRow {
                id,
                info,
                raw_since_ms,
            });
        }
        out.sort_by_key(|s| (s.info.first.is_none(), s.info.first, s.id));
        Ok(out)
    }

    /// The oldest raw reading or text row still kept.
    fn raw_since(&mut self, id: i64, kind: SeriesKind) -> Result<Option<i64>, HistoryError> {
        if kind == SeriesKind::Text {
            return Ok(self.conn.query_row(
                "SELECT MIN(at_ms) FROM text_states WHERE series_id = ?1",
                [id],
                |r| r.get(0),
            )?);
        }
        let block: Option<(i64, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT hour, data FROM num_blocks WHERE series_id = ?1 ORDER BY hour LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let from_block = match block {
            Some((hour, data)) => codec::decode(hour, &data)
                .map_err(corrupt)?
                .first()
                .map(|p| p.0)
                .or(Some(hour * HOUR_MS)),
            None => None,
        };
        let staged: Option<i64> = self.conn.query_row(
            "SELECT MIN(at_ms) FROM staging WHERE series_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        Ok([from_block, staged].into_iter().flatten().min())
    }

    /// Staged readings with `lo <= at < hi`, in time order.
    fn staged_points(&self, id: i64, lo: i64, hi: i64) -> Result<Points, HistoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT at_ms, raw FROM staging WHERE series_id = ?1 AND at_ms >= ?2 AND at_ms < ?3
             ORDER BY at_ms, id",
        )?;
        let rows = stmt.query_map(params![id, lo, hi], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (at, raw) = row?;
            let sample = raw.map_or(Sample::Gap, |s| Sample::parse(&s));
            out.push((at, sample));
        }
        Ok(out)
    }

    fn block_points(&self, id: i64, hour: i64) -> Result<Points, HistoryError> {
        let data: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT data FROM num_blocks WHERE series_id = ?1 AND hour = ?2",
                params![id, hour],
                |r| r.get(0),
            )
            .optional()?;
        match data {
            Some(d) => codec::decode(hour, &d).map_err(corrupt),
            None => Ok(Vec::new()),
        }
    }

    /// The hours with data in `[lo, hi)`, ascending: blocks plus the staged ones.
    fn numeric_hours(
        &self,
        id: i64,
        lo: i64,
        hi: i64,
        staged: &Points,
    ) -> Result<BTreeSet<i64>, HistoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT hour FROM num_blocks WHERE series_id = ?1 AND hour >= ?2 AND hour <= ?3",
        )?;
        let mut hours: BTreeSet<i64> = stmt
            .query_map(params![id, hour_of(lo), hour_of(hi - 1)], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        hours.extend(staged.iter().map(|p| hour_of(p.0)));
        Ok(hours)
    }

    /// Up to `n` raw numeric points with `lo <= at < hi`, from the newest or oldest end, in time
    /// order. Hours are decoded one by one and decoding stops once there are enough.
    fn numeric_points(
        &self,
        id: i64,
        lo: i64,
        hi: i64,
        n: usize,
        newest: bool,
    ) -> Result<Points, HistoryError> {
        if lo >= hi {
            return Ok(Vec::new());
        }
        let staged = self.staged_points(id, lo, hi)?;
        let hours = self.numeric_hours(id, lo, hi, &staged)?;
        let mut by_hour: BTreeMap<i64, Points> = BTreeMap::new();
        for p in staged {
            by_hour.entry(hour_of(p.0)).or_default().push(p);
        }
        let order: Vec<i64> = if newest {
            hours.into_iter().rev().collect()
        } else {
            hours.into_iter().collect()
        };
        let mut chunks: Vec<Points> = Vec::new();
        let mut have = 0;
        for hour in order {
            let packed = self.block_points(id, hour)?;
            let merged = codec::merge(packed, by_hour.remove(&hour).unwrap_or_default());
            let kept: Points = merged
                .into_iter()
                .filter(|p| p.0 >= lo && p.0 < hi)
                .collect();
            have += kept.len();
            chunks.push(kept);
            if have >= n {
                break;
            }
        }
        if newest {
            chunks.reverse();
        }
        let mut all: Points = chunks.into_iter().flatten().collect();
        if all.len() > n {
            if newest {
                all.drain(..all.len() - n);
            } else {
                all.truncate(n);
            }
        }
        Ok(all)
    }

    /// The newest numeric point with `at < t`.
    fn numeric_before(&self, id: i64, t: i64) -> Result<Option<(i64, Sample)>, HistoryError> {
        let staged = self.staged_before(id, t)?;
        let mut stmt = self.conn.prepare(
            "SELECT hour, data FROM num_blocks WHERE series_id = ?1 AND hour <= ?2
             ORDER BY hour DESC",
        )?;
        let mut rows = stmt.query(params![id, hour_of(t - 1)])?;
        let mut packed = None;
        while let Some(row) = rows.next()? {
            let hour: i64 = row.get(0)?;
            let data: Vec<u8> = row.get(1)?;
            let points = codec::decode(hour, &data).map_err(corrupt)?;
            if let Some(p) = points.into_iter().rfind(|p| p.0 < t) {
                packed = Some(p);
                break;
            }
        }
        Ok(match (packed, staged) {
            (Some(a), Some(b)) => Some(if b.0 >= a.0 { b } else { a }),
            (a, b) => a.or(b),
        })
    }

    fn staged_before(&self, id: i64, t: i64) -> Result<Option<(i64, Sample)>, HistoryError> {
        let row: Option<(i64, Option<String>)> = self
            .conn
            .query_row(
                "SELECT at_ms, raw FROM staging WHERE series_id = ?1 AND at_ms < ?2
                 ORDER BY at_ms DESC, id DESC LIMIT 1",
                params![id, t],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(at, raw)| (at, raw.map_or(Sample::Gap, |s| Sample::parse(&s)))))
    }

    /// Text rows with `lo <= at < hi`, oldest first, at most `n` from the chosen end.
    fn text_rows(
        &self,
        id: i64,
        lo: i64,
        hi: i64,
        n: usize,
        newest: bool,
    ) -> Result<Vec<(i64, String, i64)>, HistoryError> {
        let sql = if newest {
            "SELECT at_ms, state, attrs_id FROM text_states
             WHERE series_id = ?1 AND at_ms >= ?2 AND at_ms < ?3 ORDER BY at_ms DESC LIMIT ?4"
        } else {
            "SELECT at_ms, state, attrs_id FROM text_states
             WHERE series_id = ?1 AND at_ms >= ?2 AND at_ms < ?3 ORDER BY at_ms LIMIT ?4"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let limit = i64::try_from(n).unwrap_or(i64::MAX);
        let mut rows: Vec<(i64, String, i64)> = stmt
            .query_map(params![id, lo, hi, limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        if newest {
            rows.reverse();
        }
        Ok(rows)
    }

    /// The newest text row with `at < t`.
    fn text_before(&self, id: i64, t: i64) -> Result<Option<(i64, String, i64)>, HistoryError> {
        Ok(self
            .conn
            .query_row(
                "SELECT at_ms, state, attrs_id FROM text_states
                 WHERE series_id = ?1 AND at_ms < ?2 ORDER BY at_ms DESC LIMIT 1",
                params![id, t],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    fn attributes(
        &self,
        id: i64,
        cache: &mut HashMap<i64, lar_plugin_api::Attributes>,
    ) -> Result<lar_plugin_api::Attributes, HistoryError> {
        if let Some(a) = cache.get(&id) {
            return Ok(a.clone());
        }
        let json: Option<String> = self
            .conn
            .query_row("SELECT json FROM attributes WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        let attrs: lar_plugin_api::Attributes = json
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        cache.insert(id, attrs.clone());
        Ok(attrs)
    }

    /// Hourly statistics of a series with `lo <= start < hi` (milliseconds), oldest first.
    fn hour_stats(
        &self,
        id: i64,
        lo: i64,
        hi: i64,
        limit: i64,
        newest: bool,
    ) -> Result<Vec<Stat>, HistoryError> {
        let sql = if newest {
            "SELECT start_s, mean, min, max, secs FROM stats_hour
             WHERE series_id = ?1 AND start_s * 1000 >= ?2 AND start_s * 1000 < ?3
             ORDER BY start_s DESC LIMIT ?4"
        } else {
            "SELECT start_s, mean, min, max, secs FROM stats_hour
             WHERE series_id = ?1 AND start_s * 1000 >= ?2 AND start_s * 1000 < ?3
             ORDER BY start_s LIMIT ?4"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows: Vec<(i64, f64, f64, f64, f64)> = stmt
            .query_map(params![id, lo, hi, limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut out = rows
            .into_iter()
            .map(|(s, m, lo, hi, secs)| stat_from(s, m, lo, hi, secs))
            .collect::<Result<Vec<_>, _>>()?;
        if newest {
            out.reverse();
        }
        Ok(out)
    }

    /// Rows of one series for the readings table, in time order, at most `n` from the chosen end.
    fn reading_rows(
        &self,
        s: &SeriesRow,
        lo: i64,
        hi: i64,
        n: usize,
        newest: bool,
    ) -> Result<Vec<ReadingRow>, HistoryError> {
        let unit = s.info.key.unit.clone();
        let mut out = Vec::new();
        if s.info.key.kind == SeriesKind::Text {
            let rows = self.text_rows(s.id, lo, hi, n, newest)?;
            for (i, (at, state, _)) in rows.iter().enumerate() {
                let until = match rows.get(i + 1) {
                    Some(next) => Some(next.0),
                    None => self.conn.query_row(
                        "SELECT MIN(at_ms) FROM text_states WHERE series_id = ?1 AND at_ms > ?2",
                        params![s.id, at],
                        |r| r.get::<_, Option<i64>>(0),
                    )?,
                };
                out.push(ReadingRow {
                    at: ts(*at)?,
                    value: Recorded::Text(state.clone()),
                    unit: unit.clone(),
                    until: until.map(ts).transpose()?,
                    hourly: None,
                });
            }
            return Ok(out);
        }
        for (at, sample) in self.numeric_points(s.id, lo, hi, n, newest)? {
            out.push(ReadingRow {
                at: ts(at)?,
                value: recorded(&sample),
                unit: unit.clone(),
                until: None,
                hourly: None,
            });
        }
        // Hours older than the oldest kept raw reading only survive as statistics.
        let cutoff = s.raw_since_ms.map_or(i64::MAX, |m| hour_of(m) * HOUR_MS);
        let limit = i64::try_from(n).unwrap_or(i64::MAX);
        for stat in self.hour_stats(s.id, lo, hi.min(cutoff), limit, newest)? {
            out.push(ReadingRow {
                at: stat.start,
                value: Recorded::Num(stat.mean),
                unit: unit.clone(),
                until: None,
                hourly: Some(stat),
            });
        }
        out.sort_by_key(|r| r.at);
        if out.len() > n {
            if newest {
                out.drain(..out.len() - n);
            } else {
                out.truncate(n);
            }
        }
        Ok(out)
    }

    fn any_rows(&self, all: &[SeriesRow], lo: i64, hi: i64) -> Result<bool, HistoryError> {
        for s in all {
            if !self.reading_rows(s, lo, hi, 1, true)?.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The series a chart or statistics query uses: the largest `last`, ties to numeric, then the
    /// newest id.
    fn newest_series(all: &[SeriesRow], numeric_only: bool) -> Option<&SeriesRow> {
        all.iter()
            .filter(|s| !numeric_only || s.info.key.kind == SeriesKind::Numeric)
            .max_by_key(|s| (s.info.last, s.info.key.kind == SeriesKind::Numeric, s.id))
    }

    // ---- the queries ----

    /// An entity's series, oldest first.
    pub(crate) fn read_series(&mut self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError> {
        Ok(self
            .series_rows(entity_id)?
            .into_iter()
            .map(|s| s.info)
            .collect())
    }

    /// A page of the readings table.
    pub(crate) fn read_readings(
        &mut self,
        q: &ReadingsQuery,
    ) -> Result<ReadingsPage, HistoryError> {
        if q.limit == 0 {
            return Err(HistoryError::BadQuery("limit must be at least 1".into()));
        }
        let all = self.series_rows(&q.entity_id)?;
        let start = q.start.as_millisecond();
        let end = q.end.as_millisecond();
        let (lo, hi, newest) = match q.page {
            crate::Page::Newest => (start, end, true),
            crate::Page::Before(t) => (start, end.min(t.as_millisecond()), true),
            crate::Page::After(t) => (start.max(t.as_millisecond().saturating_add(1)), end, false),
        };
        let mut rows = Vec::new();
        for s in &all {
            rows.extend(self.reading_rows(s, lo, hi, q.limit + 1, newest)?);
        }
        // Newest first overall; for `After`, the `limit` oldest are kept first.
        if newest {
            rows.sort_by_key(|r| std::cmp::Reverse(r.at));
        } else {
            rows.sort_by_key(|r| r.at);
        }
        let more = rows.len() > q.limit;
        rows.truncate(q.limit);
        if !newest {
            rows.reverse();
        }
        let (earlier, later) = match q.page {
            crate::Page::Newest => (more, false),
            crate::Page::Before(t) => (
                more,
                self.any_rows(&all, start.max(t.as_millisecond()), end)?,
            ),
            crate::Page::After(t) => (
                self.any_rows(&all, start, end.min(t.as_millisecond().saturating_add(1)))?,
                more,
            ),
        };
        Ok(ReadingsPage {
            rows,
            earlier,
            later,
        })
    }

    /// Chart data for the entity's newest series.
    pub(crate) fn read_chart(&mut self, q: &ChartQuery) -> Result<Chart, HistoryError> {
        let all = self.series_rows(&q.entity_id)?;
        let Some(cur) = Self::newest_series(&all, false).cloned() else {
            return Ok(Chart {
                data: ChartData::Empty,
                note: None,
            });
        };
        let mut units: Vec<&str> = Vec::new();
        for s in &all {
            let unit = s.info.key.unit.as_str();
            if s.id != cur.id
                && s.info.key.kind == SeriesKind::Numeric
                && !unit.is_empty()
                && unit != cur.info.key.unit
                && !units.contains(&unit)
            {
                units.push(unit);
            }
        }
        let note = (!units.is_empty()).then(|| {
            format!(
                "Earlier readings were in {}; they are in the table.",
                units.join(", ")
            )
        });
        let start = q.start.as_millisecond();
        let stop = q.end.min(q.now).as_millisecond();
        let unit = cur.info.key.unit.clone();

        let data = if cur.info.key.kind == SeriesKind::Text {
            let mut rows: Vec<(Timestamp, String)> = Vec::new();
            if let Some((_, state, _)) = self.text_before(cur.id, start)? {
                rows.push((q.start, state));
            }
            for (at, state, _) in self.text_rows(cur.id, start, stop, usize::MAX >> 1, false)? {
                rows.push((ts(at)?, state));
            }
            chart::timeline(&rows, q.start, q.end, q.now)
        } else {
            // When nothing older than the raw readings exists (no purge yet, no import), the raw
            // window reaches back to `start`: a new install's 24 h chart shows every reading
            // instead of hourly rows for the few hours since recording began. Compared in whole
            // hours, because the oldest hourly row starts at the top of the first reading's hour;
            // a purge removes whole hours and an import only adds hours before the first reading.
            let raw_since = match (cur.info.first, cur.info.raw_since) {
                (Some(first), Some(raw))
                    if hour_of(first.as_millisecond()) >= hour_of(raw.as_millisecond()) =>
                {
                    Some(raw.min(q.start))
                }
                (_, raw) => raw,
            };
            match chart::pick_source(q.start, q.end, raw_since, cur.info.has_stats) {
                Source::Hourly => {
                    let hours = self.hour_stats(
                        cur.id,
                        hour_of(start) * HOUR_MS,
                        q.end.as_millisecond(),
                        i64::MAX,
                        false,
                    )?;
                    if hours.is_empty() {
                        ChartData::Empty
                    } else {
                        ChartData::Hourly { unit, hours }
                    }
                }
                Source::Raw => {
                    let mut samples: Vec<(Timestamp, Option<f64>)> = Vec::new();
                    if let Some((_, s)) = self.numeric_before(cur.id, start)? {
                        samples.push((q.start, s.value()));
                    }
                    for (at, s) in
                        self.numeric_points(cur.id, start, stop, usize::MAX >> 1, false)?
                    {
                        samples.push((ts(at)?, s.value()));
                    }
                    chart::numeric(&unit, &samples, q.start, q.end, q.now, q.width)
                }
            }
        };
        Ok(Chart { data, note })
    }

    /// HA-shaped history.
    pub(crate) fn read_period(
        &mut self,
        q: &PeriodQuery,
    ) -> Result<Vec<Vec<PeriodState>>, HistoryError> {
        let start = q.start.as_millisecond();
        let end = q.end.as_millisecond();
        let too_large =
            || HistoryError::TooLarge("more than 50000 rows; ask for a shorter range".into());
        let mut attr_cache = HashMap::new();
        let mut total = 0usize;
        let mut result = Vec::new();
        for entity in &q.entity_ids {
            let all = self.series_rows(entity)?;
            // (time, state, attributes), from every series of the entity.
            let mut rows: Vec<(i64, String, lar_plugin_api::Attributes)> = Vec::new();
            let mut before: Option<(i64, String, lar_plugin_api::Attributes)> = None;
            for s in &all {
                let mut mine: Vec<(i64, String, lar_plugin_api::Attributes)> = Vec::new();
                let mut prior = None;
                if s.info.key.kind == SeriesKind::Text {
                    if let Some((at, state, a)) = self.text_before(s.id, start)? {
                        prior = Some((at, state, self.attributes(a, &mut attr_cache)?));
                    }
                    for (at, state, a) in
                        self.text_rows(s.id, start, end, MAX_PERIOD_ROWS + 1, false)?
                    {
                        mine.push((at, state, self.attributes(a, &mut attr_cache)?));
                    }
                } else {
                    let mut attrs = lar_plugin_api::Attributes::new();
                    if !s.info.key.unit.is_empty() {
                        attrs.insert(
                            "unit_of_measurement".into(),
                            serde_json::Value::String(s.info.key.unit.clone()),
                        );
                    }
                    let fmt = |sample: &Sample| {
                        sample
                            .value()
                            .map_or_else(|| "unavailable".to_owned(), |v| format!("{v}"))
                    };
                    if let Some((at, sample)) = self.numeric_before(s.id, start)? {
                        prior = Some((at, fmt(&sample), attrs.clone()));
                    }
                    for (at, sample) in
                        self.numeric_points(s.id, start, end, MAX_PERIOD_ROWS + 1, false)?
                    {
                        mine.push((at, fmt(&sample), attrs.clone()));
                    }
                }
                total += mine.len();
                if total > MAX_PERIOD_ROWS {
                    return Err(too_large());
                }
                rows.extend(mine);
                if let Some(p) = prior
                    && before.as_ref().is_none_or(|b| p.0 >= b.0)
                {
                    before = Some(p);
                }
            }
            rows.sort_by_key(|r| r.0);
            let mut states = Vec::with_capacity(rows.len() + 1);
            if let Some((_, state, attributes)) = before {
                states.push(PeriodState {
                    entity_id: entity.clone(),
                    state,
                    attributes,
                    last_changed: q.start,
                });
            }
            for (at, state, attributes) in rows {
                states.push(PeriodState {
                    entity_id: entity.clone(),
                    state,
                    attributes,
                    last_changed: ts(at)?,
                });
            }
            total += usize::from(states.first().is_some_and(|s| s.last_changed == q.start));
            if total > MAX_PERIOD_ROWS {
                return Err(too_large());
            }
            if !states.is_empty() {
                result.push(states);
            }
        }
        Ok(result)
    }

    /// 5-minute or hourly statistics.
    pub(crate) fn read_statistics(
        &mut self,
        q: &StatsQuery,
    ) -> Result<Vec<(String, Vec<Stat>)>, HistoryError> {
        let start = q.start.as_millisecond();
        let end = q.end.as_millisecond();
        let mut out = Vec::new();
        for entity in &q.entity_ids {
            let all = self.series_rows(entity)?;
            let Some(s) = Self::newest_series(&all, true) else {
                continue;
            };
            let stats = match q.period {
                Period::Hour => self.hour_stats(s.id, start, end, i64::MAX, false)?,
                Period::FiveMinutes => self.five_minute_stats(s.id, start, end)?,
            };
            if !stats.is_empty() {
                out.push((entity.clone(), stats));
            }
        }
        Ok(out)
    }

    /// `stats_5m` plus the unpacked staged rows; rows of one window are merged, weighted by the
    /// seconds each covers (D34).
    fn five_minute_stats(&self, id: i64, lo: i64, hi: i64) -> Result<Vec<Stat>, HistoryError> {
        let mut windows: BTreeMap<i64, (f64, f64, f64, f64)> = BTreeMap::new(); // (mean*secs, min, max, secs)
        let mut means: BTreeMap<i64, f64> = BTreeMap::new();
        for table in ["stats_5m", "stats_staging"] {
            let sql = format!(
                "SELECT start_s, mean, min, max, secs FROM {table}
                 WHERE series_id = ?1 AND start_s * 1000 >= ?2 AND start_s * 1000 < ?3
                 ORDER BY start_s"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params![id, lo, hi], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, f64>(4)?,
                ))
            })?;
            for row in rows {
                let (start_s, mean, min, max, secs) = row?;
                means.entry(start_s).or_insert(mean);
                let e =
                    windows
                        .entry(start_s)
                        .or_insert((0.0, f64::INFINITY, f64::NEG_INFINITY, 0.0));
                e.0 += mean * secs;
                e.1 = e.1.min(min);
                e.2 = e.2.max(max);
                e.3 += secs;
            }
        }
        windows
            .into_iter()
            .map(|(start_s, (weighted, min, max, secs))| {
                let mean = if secs > 0.0 {
                    weighted / secs
                } else {
                    means.get(&start_s).copied().unwrap_or(0.0)
                };
                stat_from(start_s, mean, min, max, secs)
            })
            .collect()
    }

    /// File sizes, series count, growth and gaps.
    pub(crate) fn read_status(&mut self) -> Result<HistoryStatus, HistoryError> {
        let bytes = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        let mut wal = self.path.clone().into_os_string();
        wal.push("-wal");
        let wal_bytes = std::fs::metadata(wal).map_or(0, |m| m.len());
        let series: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM series", [], |r| r.get(0))?;

        let mut stmt = self
            .conn
            .prepare("SELECT day, bytes FROM size_log ORDER BY day DESC")?;
        let log: Vec<(Date, i64)> = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .filter_map(Result::ok)
            .filter_map(|(d, b)| d.parse::<Date>().ok().map(|d| (d, b)))
            .collect();
        drop(stmt);
        let growth_per_day = log.first().and_then(|(newest_day, newest_bytes)| {
            // The oldest entry within the last 8 days (the newest day and the 7 before it).
            let (oldest_day, oldest_bytes) = log
                .iter()
                .filter(|(d, _)| (*newest_day - *d).get_days() <= 7)
                .min_by_key(|(d, _)| *d)?;
            let days = i64::from((*newest_day - *oldest_day).get_days());
            (days > 0).then(|| (newest_bytes - oldest_bytes) / days)
        });

        let mut stmt = self.conn.prepare(
            "SELECT from_ms, to_ms FROM gaps ORDER BY to_ms DESC, from_ms DESC LIMIT 10",
        )?;
        let raw: Vec<(i64, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let gaps = raw
            .into_iter()
            .map(|(a, b)| Ok((ts(a)?, ts(b)?)))
            .collect::<Result<Vec<_>, HistoryError>>()?;

        Ok(HistoryStatus {
            path: self.path.clone(),
            bytes,
            wal_bytes,
            series: u64::try_from(series).unwrap_or(0),
            growth_per_day,
            gaps,
            write_errors: 0,
            last_write: None,
        })
    }
}

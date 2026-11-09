//! Writes: append, pack, purge, import (Phase 3 plan sections 5.3 and 5.5, D29, D34, D43).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_config::KeepRaw;
use lar_plugin_api::Attributes;
use rusqlite::{OptionalExtension, params};

use super::SqliteHistory;
use crate::codec::{self, Sample};
use crate::{
    HistoryError, ImportReport, KEEP_5M, Op, PackReport, PurgeReport, Rules, SeriesKey, Stat,
    hour_of,
};

const HOUR_MS: i64 = 3_600_000;
/// D43: gap rows are kept for a year.
const KEEP_GAPS_MS: i64 = 365 * 24 * HOUR_MS;
/// How many 1 ms steps a colliding text row may move before it is dropped.
const TEXT_SHIFTS: i64 = 1000;

/// One 5-minute or hourly statistics row without its key.
#[derive(Clone, Copy)]
struct Agg {
    mean: f64,
    min: f64,
    max: f64,
    secs: f64,
}

impl Agg {
    /// Mean weighted by covered seconds, min of mins, max of maxes, sum of seconds (D34).
    fn fold(self, o: Agg) -> Agg {
        let secs = self.secs + o.secs;
        let mean = if secs > 0.0 {
            (self.mean * self.secs + o.mean * o.secs) / secs
        } else {
            (self.mean + o.mean) / 2.0
        };
        Agg {
            mean,
            min: self.min.min(o.min),
            max: self.max.max(o.max),
            secs,
        }
    }
}

/// FNV-1a, 64 bit: a cheap hash to find attribute sets; the JSON is compared too.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn corrupt(e: codec::CodecError) -> HistoryError {
    HistoryError::Corrupt(e.to_string())
}

impl SqliteHistory {
    /// Runs `f` in one `BEGIN IMMEDIATE` transaction. A failure rolls back and forgets cached
    /// series ids, since the rollback may have undone their creation.
    fn in_tx<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, HistoryError>,
    ) -> Result<T, HistoryError> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let result = f(self);
        let result = match result {
            Ok(v) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(v),
                Err(e) => Err(HistoryError::from(e)),
            },
            Err(e) => Err(e),
        };
        if result.is_err() {
            let _ = self.conn.execute_batch("ROLLBACK");
            self.series_cache.clear();
        }
        result
    }

    fn series_id_created(&mut self, key: &SeriesKey) -> Result<i64, HistoryError> {
        self.series_id(key, true)?
            .ok_or_else(|| HistoryError::Backend("series vanished after creation".to_owned()))
    }

    /// One transaction: staging rows, text rows, 5-minute statistics, gaps.
    pub(crate) fn append_ops(&mut self, ops: &[Op]) -> Result<(), HistoryError> {
        if ops.is_empty() {
            return Ok(());
        }
        self.in_tx(|s| s.append_inner(ops))
    }

    fn append_inner(&mut self, ops: &[Op]) -> Result<(), HistoryError> {
        // series id -> (earliest, latest) reading time in this batch
        let mut touched: HashMap<i64, (i64, i64)> = HashMap::new();
        let mut touch = |sid: i64, at_ms: i64| {
            let e = touched.entry(sid).or_insert((at_ms, at_ms));
            e.0 = e.0.min(at_ms);
            e.1 = e.1.max(at_ms);
        };
        for op in ops {
            match op {
                Op::Reading { key, at_ms, raw } => {
                    let sid = self.series_id_created(key)?;
                    self.conn
                        .prepare("INSERT INTO staging (series_id, at_ms, raw) VALUES (?1, ?2, ?3)")?
                        .execute(params![sid, at_ms, raw.as_deref()])?;
                    touch(sid, *at_ms);
                }
                Op::Text { key, at_ms, state } => {
                    let sid = self.series_id_created(key)?;
                    self.insert_text(sid, *at_ms, &state.state, &state.attributes)?;
                    touch(sid, *at_ms);
                }
                Op::Stat5m {
                    key,
                    start_s,
                    mean,
                    min,
                    max,
                    secs,
                } => {
                    let sid = self.series_id_created(key)?;
                    self.conn
                        .prepare(
                            "INSERT INTO stats_staging (series_id, start_s, mean, min, max, secs) \
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        )?
                        .execute(params![sid, start_s, mean, min, max, secs])?;
                }
                Op::Gap { from_ms, to_ms } => {
                    self.conn
                        .prepare("INSERT INTO gaps (from_ms, to_ms) VALUES (?1, ?2)")?
                        .execute(params![from_ms, to_ms])?;
                }
            }
        }
        for (sid, (first, last)) in touched {
            self.conn
                .prepare(
                    "UPDATE series SET first_ms = COALESCE(first_ms, ?2), \
                     last_ms = MAX(COALESCE(last_ms, ?3), ?3) WHERE id = ?1",
                )?
                .execute(params![sid, first, last])?;
        }
        Ok(())
    }

    /// Inserts a text row, skipping an identical one and nudging a clashing one by 1 ms.
    fn insert_text(
        &mut self,
        sid: i64,
        at_ms: i64,
        state: &str,
        attrs: &Attributes,
    ) -> Result<(), HistoryError> {
        let mut slot = None;
        for shift in 0..=TEXT_SHIFTS {
            let at = at_ms.saturating_add(shift);
            let existing: Option<String> = self
                .conn
                .prepare("SELECT state FROM text_states WHERE series_id = ?1 AND at_ms = ?2")?
                .query_row(params![sid, at], |r| r.get(0))
                .optional()?;
            match existing {
                None => {
                    slot = Some(at);
                    break;
                }
                Some(s) if s == state => return Ok(()),
                Some(_) => {}
            }
        }
        let Some(at) = slot else {
            tracing::warn!("history: no free millisecond for a text row; dropped");
            return Ok(());
        };
        let attrs_id = self.attributes_id(attrs)?;
        self.conn
            .prepare(
                "INSERT INTO text_states (series_id, at_ms, state, attrs_id) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![sid, at, state, attrs_id])?;
        Ok(())
    }

    /// Finds or adds an attribute set; a row is reused only when hash and JSON both match.
    fn attributes_id(&mut self, attrs: &Attributes) -> Result<i64, HistoryError> {
        let json = serde_json::to_string(attrs)
            .map_err(|e| HistoryError::Backend(format!("attributes: {e}")))?;
        // Stored as i64: the same bits as the u64 hash.
        let hash = fnv1a(json.as_bytes()) as i64;
        let found: Option<i64> = self
            .conn
            .prepare("SELECT id FROM attributes WHERE hash = ?1 AND json = ?2 LIMIT 1")?
            .query_row(params![hash, json], |r| r.get(0))
            .optional()?;
        if let Some(id) = found {
            return Ok(id);
        }
        self.conn
            .prepare("INSERT INTO attributes (hash, json) VALUES (?1, ?2)")?
            .execute(params![hash, json])?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Turns every hour before `before_hour` from staging into blocks and statistics.
    pub(crate) fn pack_hours(&mut self, before_hour: i64) -> Result<PackReport, HistoryError> {
        self.in_tx(|s| s.pack_inner(before_hour))
    }

    fn pack_inner(&mut self, before_hour: i64) -> Result<PackReport, HistoryError> {
        let mut report = PackReport {
            blocks: 0,
            readings: 0,
            stat_rows: 0,
            hours: 0,
        };
        let cutoff_ms = before_hour.saturating_mul(HOUR_MS);

        // 1. Readings into blocks.
        let mut groups: BTreeMap<(i64, i64), Vec<(i64, Sample)>> = BTreeMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT series_id, at_ms, raw FROM staging WHERE at_ms < ?1 ORDER BY id",
            )?;
            let mut rows = stmt.query(params![cutoff_ms])?;
            while let Some(r) = rows.next()? {
                let sid: i64 = r.get(0)?;
                let at: i64 = r.get(1)?;
                let raw: Option<String> = r.get(2)?;
                let sample = raw.as_deref().map_or(Sample::Gap, Sample::parse);
                groups
                    .entry((sid, hour_of(at)))
                    .or_default()
                    .push((at, sample));
                report.readings += 1;
            }
        }
        for ((sid, hour), staged) in groups {
            let old: Option<Vec<u8>> = self
                .conn
                .prepare("SELECT data FROM num_blocks WHERE series_id = ?1 AND hour = ?2")?
                .query_row(params![sid, hour], |r| r.get(0))
                .optional()?;
            let existing = match old {
                Some(bytes) => codec::decode(hour, &bytes).map_err(corrupt)?,
                None => Vec::new(),
            };
            let merged = codec::merge(existing, staged);
            let data = codec::encode(hour, &merged).map_err(corrupt)?;
            self.conn
                .prepare(
                    "INSERT OR REPLACE INTO num_blocks (series_id, hour, count, data) \
                     VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![sid, hour, merged.len() as i64, data])?;
            report.blocks += 1;
        }
        // Nobody else writes inside this transaction, so this deletes exactly the rows read.
        self.conn
            .execute("DELETE FROM staging WHERE at_ms < ?1", params![cutoff_ms])?;

        // 2. 5-minute statistics.
        let cutoff_s = before_hour.saturating_mul(3600);
        let mut windows: BTreeMap<(i64, i64), Agg> = BTreeMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT series_id, start_s, mean, min, max, secs FROM stats_staging \
                 WHERE start_s < ?1 ORDER BY id",
            )?;
            let mut rows = stmt.query(params![cutoff_s])?;
            while let Some(r) = rows.next()? {
                let a = Agg {
                    mean: r.get(2)?,
                    min: r.get(3)?,
                    max: r.get(4)?,
                    secs: r.get(5)?,
                };
                let key = (r.get::<_, i64>(0)?, r.get::<_, i64>(1)?);
                windows
                    .entry(key)
                    .and_modify(|e| *e = e.fold(a))
                    .or_insert(a);
            }
        }
        let mut hours: BTreeSet<(i64, i64)> = BTreeSet::new();
        for ((sid, start_s), mut agg) in windows {
            let old: Option<Agg> = self
                .conn
                .prepare(
                    "SELECT mean, min, max, secs FROM stats_5m WHERE series_id = ?1 AND start_s = ?2",
                )?
                .query_row(params![sid, start_s], agg_of)
                .optional()?;
            if let Some(old) = old {
                agg = old.fold(agg);
            }
            self.conn
                .prepare(
                    "INSERT OR REPLACE INTO stats_5m (series_id, start_s, mean, min, max, secs) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?
                .execute(params![sid, start_s, agg.mean, agg.min, agg.max, agg.secs])?;
            report.stat_rows += 1;
            hours.insert((sid, start_s.div_euclid(3600)));
        }
        self.conn.execute(
            "DELETE FROM stats_staging WHERE start_s < ?1",
            params![cutoff_s],
        )?;

        // 3. Hourly rows from all of the hour's 5-minute rows.
        for (sid, hour) in hours {
            let lo = hour * 3600;
            let mut stmt = self.conn.prepare(
                "SELECT mean, min, max, secs FROM stats_5m \
                 WHERE series_id = ?1 AND start_s >= ?2 AND start_s < ?3 ORDER BY start_s",
            )?;
            let rows = stmt.query_map(params![sid, lo, lo + 3600], agg_of)?;
            let mut total: Option<Agg> = None;
            for row in rows {
                let a = row?;
                total = Some(total.map_or(a, |t| t.fold(a)));
            }
            drop(stmt);
            let Some(t) = total else { continue };
            self.conn
                .prepare(
                    "INSERT OR REPLACE INTO stats_hour \
                     (series_id, start_s, mean, min, max, secs, imported) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
                )?
                .execute(params![sid, lo, t.mean, t.min, t.max, t.secs])?;
            report.hours += 1;
        }
        Ok(report)
    }

    /// Deletes what retention says is old (D43).
    pub(crate) fn purge_old(
        &mut self,
        now: Timestamp,
        rules: &Rules,
    ) -> Result<PurgeReport, HistoryError> {
        self.in_tx(|s| s.purge_inner(now, rules))
    }

    fn purge_inner(&mut self, now: Timestamp, rules: &Rules) -> Result<PurgeReport, HistoryError> {
        let mut report = PurgeReport {
            blocks: 0,
            text_rows: 0,
            stat_rows: 0,
        };
        let now_ms = now.as_millisecond();
        let all: Vec<(i64, String, i64)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, entity_id, kind FROM series")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        for (sid, entity, kind) in all {
            let KeepRaw::For(keep) = rules.for_entity(&entity).keep_raw else {
                continue;
            };
            let keep_ms = i64::try_from(keep.as_millis()).unwrap_or(i64::MAX);
            let cutoff = now_ms.saturating_sub(keep_ms);
            if kind == 0 {
                report.blocks += self.conn.execute(
                    "DELETE FROM num_blocks WHERE series_id = ?1 AND hour < ?2",
                    params![sid, hour_of(cutoff)],
                )?;
                self.conn.execute(
                    "DELETE FROM staging WHERE series_id = ?1 AND at_ms < ?2",
                    params![sid, cutoff],
                )?;
            } else {
                // Keep the newest row before the cutoff: it is the state in effect there.
                report.text_rows += self.conn.execute(
                    "DELETE FROM text_states WHERE series_id = ?1 AND at_ms < \
                     (SELECT MAX(at_ms) FROM text_states WHERE series_id = ?1 AND at_ms < ?2)",
                    params![sid, cutoff],
                )?;
            }
        }
        let keep_5m_ms = KEEP_5M.as_millis().min(i128::from(i64::MAX)) as i64;
        let cutoff_5m_s = now_ms.saturating_sub(keep_5m_ms).div_euclid(1000);
        report.stat_rows += self.conn.execute(
            "DELETE FROM stats_5m WHERE start_s < ?1",
            params![cutoff_5m_s],
        )?;
        self.conn.execute(
            "DELETE FROM gaps WHERE to_ms < ?1",
            params![now_ms.saturating_sub(KEEP_GAPS_MS)],
        )?;
        self.conn.execute(
            "DELETE FROM attributes WHERE id NOT IN (SELECT DISTINCT attrs_id FROM text_states)",
            [],
        )?;
        let pages: i64 = self.conn.query_row("PRAGMA page_count", [], |r| r.get(0))?;
        let page_size: i64 = self.conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        let day = now.to_zoned(TimeZone::UTC).date().to_string();
        self.conn.execute(
            "INSERT OR REPLACE INTO size_log (day, bytes) VALUES (?1, ?2)",
            params![day, pages * page_size],
        )?;
        Ok(report)
    }

    /// Writes hourly statistics for hours before Lar's own first reading (D40).
    pub(crate) fn import_hourly_rows(
        &mut self,
        key: &SeriesKey,
        rows: &[Stat],
    ) -> Result<ImportReport, HistoryError> {
        self.in_tx(|s| {
            let sid = s.series_id_created(key)?;
            let first: Option<i64> = s.conn.query_row(
                "SELECT first_ms FROM series WHERE id = ?1",
                params![sid],
                |r| r.get(0),
            )?;
            let mut report = ImportReport {
                imported: 0,
                skipped: 0,
            };
            for row in rows {
                let start_s = row.start.as_second();
                let ends_before = first.is_none_or(|f| start_s * 1000 + HOUR_MS <= f);
                if !ends_before {
                    report.skipped += 1;
                    continue;
                }
                let n = s
                    .conn
                    .prepare(
                        "INSERT OR IGNORE INTO stats_hour \
                         (series_id, start_s, mean, min, max, secs, imported) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
                    )?
                    .execute(params![sid, start_s, row.mean, row.min, row.max, row.secs])?;
                if n == 0 {
                    report.skipped += 1;
                } else {
                    report.imported += 1;
                }
            }
            Ok(report)
        })
    }
}

fn agg_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Agg> {
    Ok(Agg {
        mean: r.get(0)?,
        min: r.get(1)?,
        max: r.get(2)?,
        secs: r.get(3)?,
    })
}

//! The plugin's actions: `media_player.play_media`, `media_stop`, `volume_set`, and the plain actions
//! `airplay.self_test` and `airplay.discover` (D85, D89).

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::anyhow;
use lar_airplay::audio::Clip;
use lar_airplay::{AirPlayError, PlayOptions, Repeat, Target};
use lar_plugin_api::{ActionCall, Ctx, EntityId, PluginError};
use serde_json::{Map, Value, json};
use tokio::task::JoinSet;
use tracing::warn;

use crate::{Core, DISCOVER_TIMEOUT, VOLUME_KEY_PREFIX};

/// The built-in tone (D83): 440 Hz for 2 s.
pub(crate) const TONE_HZ: u32 = 440;
/// The length of the built-in tone (D83).
pub(crate) const TONE_MS: u32 = 2000;
/// The length of the built-in silence (D83).
pub(crate) const SILENCE_MS: u32 = 1000;
/// The largest repeat count.
const MAX_REPEAT: u64 = 1000;

fn bad(message: impl Into<String>) -> PluginError {
    PluginError::BadData(message.into())
}

fn data_object(call: &ActionCall) -> Result<Map<String, Value>, PluginError> {
    match &call.data {
        Value::Null => Ok(Map::new()),
        Value::Object(map) => Ok(map.clone()),
        _ => Err(bad("the action data must be an object")),
    }
}

/// A number from 0 to 1.
fn parse_level(value: &Value, field: &str) -> Result<f32, PluginError> {
    match value.as_f64() {
        Some(v) if (0.0..=1.0).contains(&v) => Ok(v as f32),
        _ => Err(bad(format!(
            "{field}: must be a number from 0 to 1, got {value}"
        ))),
    }
}

/// `once` (the default), a count from 1 to 1,000, or `forever`.
fn parse_repeat(value: Option<&Value>) -> Result<Repeat, PluginError> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Repeat::Once);
    };
    let wrong = || {
        bad(format!(
            "repeat: must be \"once\", \"forever\" or a count from 1 to {MAX_REPEAT}, got {value}"
        ))
    };
    let count = match value {
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "once" => return Ok(Repeat::Once),
            "forever" => return Ok(Repeat::Forever),
            other => other.parse::<u64>().map_err(|_| wrong())?,
        },
        Value::Number(n) => n.as_u64().ok_or_else(wrong)?,
        _ => return Err(wrong()),
    };
    if (1..=MAX_REPEAT).contains(&count) {
        // The range check above keeps it far below u32::MAX.
        Ok(Repeat::Times(u32::try_from(count).map_err(|_| wrong())?))
    } else {
        Err(wrong())
    }
}

/// Seconds, at most `limit`.
fn parse_max_duration(value: Option<&Value>, limit: Duration) -> Result<Duration, PluginError> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(limit);
    };
    let secs = value
        .as_f64()
        .filter(|s| s.is_finite() && *s > 0.0)
        .ok_or_else(|| {
            bad(format!(
                "max_duration: must be a number of seconds above 0, got {value}"
            ))
        })?;
    if secs > limit.as_secs_f64() {
        return Err(bad(format!(
            "max_duration: {secs} s is over the limit of {} s (max_duration_mins)",
            limit.as_secs()
        )));
    }
    Ok(Duration::from_secs_f64(secs))
}

enum Media {
    Tone,
    Silence,
    File(PathBuf),
}

/// One speaker to play to, with its settled volume.
struct Pick {
    idx: usize,
    target: Target,
    volume: f32,
}

fn failed_json(failed: &[(EntityId, String)]) -> Value {
    Value::Object(
        failed
            .iter()
            .map(|(id, why)| (id.to_string(), json!(why)))
            .collect(),
    )
}

impl Core {
    /// The speakers a call is aimed at; every one of them must belong to this plugin.
    fn targets(&self, call: &ActionCall) -> Result<Vec<usize>, PluginError> {
        let inner = self.lock();
        let mut out = Vec::new();
        for id in &call.target {
            let idx = inner
                .spk
                .iter()
                .position(|s| &s.id == id)
                .ok_or_else(|| bad(format!("{id} is not a speaker of the airplay plugin")))?;
            if !out.contains(&idx) {
                out.push(idx);
            }
        }
        Ok(out)
    }

    /// `builtin:tone`, `builtin:silence`, or a relative path inside `media_dir`.
    fn parse_media(&self, id: &str) -> Result<Media, PluginError> {
        match id {
            "builtin:tone" => return Ok(Media::Tone),
            "builtin:silence" => return Ok(Media::Silence),
            _ => {}
        }
        let path = Path::new(id);
        let plain = !id.is_empty()
            && path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        if !plain || path.is_absolute() {
            return Err(bad(format!(
                "media_content_id: {id:?} must be builtin:tone, builtin:silence or a file inside the media folder (no \"..\", not an absolute path)"
            )));
        }
        Ok(Media::File(
            self.config_dir.join(&self.config.media_dir).join(path),
        ))
    }

    /// Where to connect for speaker `idx`: `host:` is looked up again (addresses change), and the
    /// last known address is the fallback.
    async fn target_for(&self, idx: usize) -> Result<Target, String> {
        let (name, host, known) = {
            let inner = self.lock();
            let s = inner.spk.get(idx).ok_or("unknown speaker")?;
            (s.name().to_string(), s.cfg.host.clone(), s.address())
        };
        let addr = match host {
            Some(host) => match self.speakers.resolve(&host).await {
                Ok(addr) => Some(addr),
                Err(e) => known.ok_or_else(|| e.to_string()).map(Some)?,
            },
            None => known,
        };
        match addr {
            Some(addr) => Ok(Target { name, addr }),
            None => Err("not found on the network".to_string()),
        }
    }

    fn entity_of(&self, name: &str) -> Option<EntityId> {
        self.lock()
            .spk
            .iter()
            .find(|s| s.name() == name)
            .map(|s| s.id.clone())
    }

    /// `media_player.play_media`: starts every target and returns; the audio keeps playing.
    pub(crate) async fn play_media(
        &self,
        ctx: &Ctx,
        call: ActionCall,
    ) -> Result<Value, PluginError> {
        let data = data_object(&call)?;
        let content_id = data
            .get("media_content_id")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("media_content_id: required, a string"))?;
        let media = self.parse_media(content_id)?;
        let repeat = parse_repeat(data.get("repeat"))?;
        let limit = Duration::from_secs(u64::from(self.config.max_duration_mins) * 60);
        let max_duration = parse_max_duration(data.get("max_duration"), limit)?;
        let data_volume = match data.get("volume").filter(|v| !v.is_null()) {
            Some(v) => Some(parse_level(v, "volume")?),
            None => None,
        };
        let idxs = self.targets(&call)?;
        if idxs.is_empty() {
            return Err(bad("play_media needs at least one speaker as its target"));
        }
        let clip = match media {
            Media::Tone => Clip::tone(TONE_HZ, TONE_MS),
            Media::Silence => Clip::silence(SILENCE_MS),
            Media::File(path) => self
                .speakers
                .load_clip(&path)
                .await
                .map_err(|e| PluginError::Other(anyhow!("{content_id}: {e}")))?,
        };

        let mut failed: Vec<(EntityId, String)> = Vec::new();
        let mut picks = Vec::new();
        for idx in idxs {
            let (id, level) = {
                let inner = self.lock();
                let Some(s) = inner.spk.get(idx) else {
                    continue;
                };
                (s.id.clone(), s.level(self.config.default_volume))
            };
            // D80: a discovered speaker that fails `usable()` is refused. One with `host:` and no
            // discovery answer is still tried, since there is nothing to judge it by.
            let refusal = {
                let inner = self.lock();
                inner
                    .spk
                    .get(idx)
                    .and_then(|s| s.info.as_ref())
                    .and_then(|i| i.usable().err())
            };
            if let Some(why) = refusal {
                self.note_failure(
                    idx,
                    &AirPlayError::Unsupported(why.clone()),
                    Some(why.clone()),
                );
                failed.push((id, why));
                continue;
            }
            match self.target_for(idx).await {
                Ok(target) => picks.push(Pick {
                    idx,
                    target,
                    volume: data_volume.unwrap_or(level),
                }),
                Err(why) => {
                    self.note_failure(
                        idx,
                        &AirPlayError::Unreachable(why.clone()),
                        Some(why.clone()),
                    );
                    failed.push((id, why));
                }
            }
        }
        {
            let mut inner = self.lock();
            for p in &picks {
                if let Some(s) = inner.spk.get_mut(p.idx) {
                    s.pending_media = Some(content_id.to_string());
                    s.pending_volume = Some(p.volume);
                }
            }
        }

        // One play per distinct volume: `PlayOptions` holds a single volume for all its targets.
        let mut groups: Vec<(f32, Vec<&Pick>)> = Vec::new();
        for p in &picks {
            match groups
                .iter_mut()
                .find(|(v, _)| v.to_bits() == p.volume.to_bits())
            {
                Some((_, members)) => members.push(p),
                None => groups.push((p.volume, vec![p])),
            }
        }
        let mut set = JoinSet::new();
        for (volume, members) in groups {
            let speakers = self.speakers.clone();
            let clip = clip.clone();
            let targets: Vec<Target> = members.iter().map(|p| p.target.clone()).collect();
            let names: Vec<String> = targets.iter().map(|t| t.name.clone()).collect();
            let opts = PlayOptions {
                volume: Some(volume),
                repeat,
                max_duration: Some(max_duration),
            };
            set.spawn(async move { (names, speakers.play(targets, clip, opts).await) });
        }
        let mut started: Vec<EntityId> = Vec::new();
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok((_, report)) => {
                    for name in report.started {
                        started.extend(self.entity_of(&name));
                    }
                    for (name, error) in report.failed {
                        if let Some(idx) = self.index_of(&name) {
                            self.note_failure(idx, &error, None);
                        }
                        if let Some(id) = self.entity_of(&name) {
                            failed.push((id, error.to_string()));
                        }
                    }
                }
                Err(e) => warn!("airplay: a play task failed: {e}"),
            }
        }
        // A task that died reports nothing: its targets are neither started nor failed.
        for p in &picks {
            let known = started.contains(&self.id_at(p.idx))
                || failed.iter().any(|(id, _)| *id == self.id_at(p.idx));
            if !known {
                let why = "the play task stopped unexpectedly".to_string();
                self.note_failure(p.idx, &AirPlayError::Protocol(why.clone()), None);
                failed.push((self.id_at(p.idx), why));
            }
        }
        self.sync(ctx);

        if started.is_empty() {
            let reasons: Vec<String> = failed
                .iter()
                .map(|(id, why)| format!("{id}: {why}"))
                .collect();
            return Err(PluginError::Other(anyhow!(
                "nothing started: {}",
                reasons.join("; ")
            )));
        }
        Ok(json!({ "started": started, "failed": failed_json(&failed) }))
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        self.lock().spk.iter().position(|s| s.name() == name)
    }

    fn id_at(&self, idx: usize) -> EntityId {
        self.lock()
            .spk
            .get(idx)
            .map_or_else(|| crate::entity_id("speaker"), |s| s.id.clone())
    }

    /// Records a failed start on speaker `idx`. `text` replaces the error's own words.
    fn note_failure(&self, idx: usize, error: &AirPlayError, text: Option<String>) {
        let mut inner = self.lock();
        if let Some(s) = inner.spk.get_mut(idx) {
            s.pending_media = None;
            s.pending_volume = None;
            s.unreachable = matches!(error, AirPlayError::Unreachable(_));
            s.last_error = Some(text.unwrap_or_else(|| error.to_string()));
        }
    }

    /// `media_player.media_stop`: stops the targets, or every speaker when there are none.
    pub(crate) async fn media_stop(
        &self,
        ctx: &Ctx,
        call: ActionCall,
    ) -> Result<Value, PluginError> {
        let idxs = self.targets(&call)?;
        let names: Vec<String> = {
            let inner = self.lock();
            idxs.iter()
                .filter_map(|i| inner.spk.get(*i).map(|s| s.name().to_string()))
                .collect()
        };
        let stopped = self.speakers.stop(&names).await;
        let ids: Vec<EntityId> = stopped.iter().filter_map(|n| self.entity_of(n)).collect();
        self.sync(ctx);
        Ok(json!({ "stopped": ids }))
    }

    /// `media_player.volume_set`: stores the level, and applies it right away to a speaker that plays.
    pub(crate) async fn volume_set(
        &self,
        ctx: &Ctx,
        call: ActionCall,
    ) -> Result<Value, PluginError> {
        let data = data_object(&call)?;
        let level = match data.get("volume_level") {
            Some(v) => parse_level(v, "volume_level")?,
            None => return Err(bad("volume_level: required, a number from 0 to 1")),
        };
        let idxs = self.targets(&call)?;
        if idxs.is_empty() {
            return Err(bad("volume_set needs at least one speaker as its target"));
        }
        for idx in idxs {
            let (name, key, playing) = {
                let mut inner = self.lock();
                let Some(s) = inner.spk.get_mut(idx) else {
                    continue;
                };
                s.stored_volume = Some(level);
                (
                    s.name().to_string(),
                    format!("{VOLUME_KEY_PREFIX}{}", s.id.object_id()),
                    s.playing,
                )
            };
            ctx.kv_put_json(&key, &level);
            if playing && self.speakers.set_volume(&name, level).await {
                let mut inner = self.lock();
                if let Some(s) = inner.spk.get_mut(idx) {
                    s.playing_volume = Some(level);
                }
            }
        }
        self.sync(ctx);
        Ok(json!({ "volume_level": crate::volume_json(level) }))
    }

    /// `airplay.self_test`: light by default, deep when asked; never errors for a failing speaker.
    pub(crate) async fn self_test(
        &self,
        ctx: &Ctx,
        call: ActionCall,
    ) -> Result<Value, PluginError> {
        let data = data_object(&call)?;
        let deep = match data.get("deep") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(other) => return Err(bad(format!("deep: must be true or false, got {other}"))),
        };
        let wanted: Vec<String> = match data.get("entity_id") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect::<Option<_>>()
                .ok_or_else(|| bad("entity_id: must be an entity id or a list of them"))?,
            Some(other) => {
                return Err(bad(format!("entity_id: must be an entity id, got {other}")));
            }
        };
        let idxs: Vec<usize> = if wanted.is_empty() {
            (0..self.lock().spk.len()).collect()
        } else {
            let mut out = Vec::new();
            for w in &wanted {
                let idx = {
                    let inner = self.lock();
                    inner.spk.iter().position(|s| s.id.as_str() == w)
                }
                .ok_or_else(|| bad(format!("{w} is not a speaker of the airplay plugin")))?;
                if !out.contains(&idx) {
                    out.push(idx);
                }
            }
            out
        };

        let mut ok: Vec<EntityId> = Vec::new();
        let mut failed: Vec<(EntityId, String)> = Vec::new();
        let mut reports = Map::new();
        for idx in idxs {
            let id = self.id_at(idx);
            let result = match self.target_for(idx).await {
                Ok(target) => self
                    .speakers
                    .self_test(target, deep)
                    .await
                    .map_err(|e| (e.to_string(), e)),
                Err(why) => Err((why.clone(), AirPlayError::Unreachable(why))),
            };
            let mut inner = self.lock();
            let Some(s) = inner.spk.get_mut(idx) else {
                continue;
            };
            match result {
                Ok(report) => {
                    s.test_error = None;
                    s.unreachable = false;
                    ok.push(id.clone());
                    reports.insert(
                        id.to_string(),
                        json!({
                            "model": report.model,
                            "source_version": report.source_version,
                            "connect_ms": report.connect_ms,
                            "pair_ms": report.pair_ms,
                            "stream_ms": report.stream_ms,
                        }),
                    );
                }
                Err((why, error)) => {
                    s.test_error = Some(why.clone());
                    s.unreachable = matches!(error, AirPlayError::Unreachable(_));
                    failed.push((id, why));
                }
            }
        }
        self.sync(ctx);
        Ok(json!({ "ok": ok, "failed": failed_json(&failed), "reports": reports }))
    }

    /// `airplay.discover`: what answers on the network, and whether Lar can use it.
    pub(crate) async fn discover(&self, call: ActionCall) -> Result<Value, PluginError> {
        let _ = call;
        let infos = self
            .speakers
            .discover(DISCOVER_TIMEOUT)
            .await
            .map_err(|e| PluginError::Other(anyhow!("discovery failed: {e}")))?;
        let configured: Vec<String> = self
            .lock()
            .spk
            .iter()
            .map(|s| s.name().to_ascii_lowercase())
            .collect();
        let rows: Vec<Value> = infos
            .iter()
            .map(|info| {
                json!({
                    "name": info.name,
                    "model": info.model,
                    "os_version": info.os_version,
                    "address": super::info_addr(info).map(|a| a.to_string()),
                    "usable": info.usable().err().unwrap_or_else(|| "usable".to_string()),
                    "configured": configured.contains(&info.name.trim().to_ascii_lowercase()),
                })
            })
            .collect();
        Ok(json!({ "speakers": rows }))
    }
}

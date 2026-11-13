//! The contents of `plugins/airplay.yaml`. Doc comments here become the settings form's help text.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

use lar_plugin_api::{EntityId, slugify};
use schemars::JsonSchema;
use serde::Deserialize;

fn d_media() -> String {
    "media".to_string()
}

fn d_volume() -> f32 {
    0.5
}

fn d_max() -> u32 {
    30
}

fn d_rediscover() -> u32 {
    10
}

/// The contents of `plugins/airplay.yaml`.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The speakers Lar may play to, 1 to 16.
    pub speakers: Vec<SpeakerConfig>,
    /// The folder holding sound files (WAV), relative to the config directory.
    #[serde(default = "d_media")]
    pub media_dir: String,
    /// The volume for speakers that don't set their own, 0.0 to 1.0.
    #[serde(default = "d_volume")]
    pub default_volume: f32,
    /// No play may run longer than this many minutes (1 to 240).
    #[serde(default = "d_max")]
    pub max_duration_mins: u32,
    /// How often to look for speakers again, in minutes. 0 looks only at start-up.
    #[serde(default = "d_rediscover")]
    pub rediscover_mins: u32,
}

/// One speaker.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeakerConfig {
    /// The AirPlay name, as discovery shows it; also the entity's name.
    pub name: String,
    /// An address (or name) to use instead of discovery: "host" or "host:port".
    #[serde(default)]
    pub host: Option<String>,
    /// This speaker's default volume, 0.0 to 1.0.
    #[serde(default)]
    pub volume: Option<f32>,
}

/// The entity id of a speaker: `media_player.<slug of the name>`.
pub fn entity_id(name: &str) -> EntityId {
    let mut slug = slugify(name);
    if slug.is_empty() {
        // `validate` rejects such names; this keeps the function total.
        slug = "speaker".to_string();
    }
    #[allow(clippy::expect_used)]
    EntityId::new(format!("media_player.{slug}"))
        .expect("slugify yields only lowercase letters, digits and '_'")
}

/// Whether `host` is "name", "name:port", "ip" or "ip:port" with a port from 1 to 65535.
fn host_ok(host: &str) -> bool {
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    if let Ok(addr) = host.parse::<SocketAddr>() {
        return addr.port() != 0;
    }
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    if let Some(port) = port {
        match port.parse::<u16>() {
            Ok(p) if p != 0 => {}
            _ => return false,
        }
    }
    !name.is_empty()
        && name.len() <= 253
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

fn volume_ok(v: f32) -> bool {
    (0.0..=1.0).contains(&v)
}

impl Config {
    /// 1–16 speakers; names unique and not empty, slugs unique; volumes 0–1; max_duration_mins 1–240;
    /// host is "name", "name:port", "ip" or "ip:port" with port 1–65535.
    pub fn validate(&self) -> Result<(), String> {
        if self.speakers.is_empty() || self.speakers.len() > 16 {
            return Err(format!(
                "speakers: list 1 to 16 speakers, found {}",
                self.speakers.len()
            ));
        }
        if !volume_ok(self.default_volume) {
            return Err(format!(
                "default_volume: must be between 0 and 1, got {}",
                self.default_volume
            ));
        }
        if !(1..=240).contains(&self.max_duration_mins) {
            return Err(format!(
                "max_duration_mins: must be between 1 and 240, got {}",
                self.max_duration_mins
            ));
        }
        let mut slugs: HashMap<String, &str> = HashMap::new();
        for (i, speaker) in self.speakers.iter().enumerate() {
            let name = speaker.name.trim();
            if name.is_empty() {
                return Err(format!("speakers[{i}].name: must not be empty"));
            }
            // `slugify` turns a name with no letters or digits into "unnamed", so test the name.
            let slug = slugify(name);
            if !name.bytes().any(|b| b.is_ascii_alphanumeric()) {
                return Err(format!(
                    "speakers[{i}].name: {name:?} needs at least one letter or digit"
                ));
            }
            if let Some(other) = slugs.insert(slug, name) {
                return Err(if other == name {
                    format!("speakers[{i}].name: {name:?} is listed twice")
                } else {
                    format!(
                        "speakers[{i}].name: {name:?} and {other:?} would share the entity id {}",
                        entity_id(name)
                    )
                });
            }
            if let Some(volume) = speaker.volume
                && !volume_ok(volume)
            {
                return Err(format!(
                    "speakers[{i}].volume: must be between 0 and 1, got {volume}"
                ));
            }
            if let Some(host) = &speaker.host
                && !host_ok(host)
            {
                return Err(format!(
                    "speakers[{i}].host: {host:?} must be a name or IP address, optionally followed by :port (1 to 65535)"
                ));
            }
        }
        Ok(())
    }
}

//! The contents of `plugins/deco.yaml`. Doc comments here become the settings form's help text.

use std::collections::HashMap;
use std::fmt;

use lar_plugin_api::{PluginError, slugify};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::model::Mac;

fn admin() -> String {
    "admin".to_string()
}

fn thirty() -> u64 {
    30
}

fn six_hundred() -> u64 {
    600
}

fn ten() -> u64 {
    10
}

fn yes() -> bool {
    true
}

/// The contents of `plugins/deco.yaml`. Doc comments here become the settings form's help text.
#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecoConfig {
    /// The main Deco's address: `192.168.68.1` or `http://192.168.68.1`. Plain HTTP only.
    pub host: String,
    /// The Deco owner's password (the TP-Link ID password the Deco app signs in with).
    #[schemars(extend("writeOnly" = true))]
    pub password: String,
    /// The Deco's local user name. Always `admin` on current firmware.
    #[serde(default = "admin")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub username: String,
    /// The people Lar tracks.
    #[serde(default)]
    pub people: Vec<PersonConfig>,
    /// Seconds between client polls (1-3600; default 30).
    #[serde(default = "thirty")]
    pub poll_interval_secs: u64,
    /// Seconds a person must be gone before they are away (0-86400; default 600).
    #[serde(default = "six_hundred")]
    pub consider_home_secs: u64,
    /// Seconds without a working poll before trackers become unavailable (60-86400; default 600).
    #[serde(default = "six_hundred")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub outage_secs: u64,
    /// Seconds between reads of the Deco units list (60-86400; default 600).
    #[serde(default = "six_hundred")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub device_list_interval_secs: u64,
    /// Seconds before one request to the Deco times out (1-60; default 10).
    #[serde(default = "ten")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub request_timeout_secs: u64,
}

impl fmt::Debug for DecoConfig {
    // The owner password must never reach a log or a trace.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecoConfig")
            .field("host", &self.host)
            .field("password", &"<redacted>")
            .field("username", &self.username)
            .field("people", &self.people)
            .field("poll_interval_secs", &self.poll_interval_secs)
            .field("consider_home_secs", &self.consider_home_secs)
            .field("outage_secs", &self.outage_secs)
            .field("device_list_interval_secs", &self.device_list_interval_secs)
            .field("request_timeout_secs", &self.request_timeout_secs)
            .finish()
    }
}

/// One tracked person.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonConfig {
    /// What Lar calls them. The entity id comes from it: "Jim" gives `device_tracker.jim`.
    pub name: String,
    /// Their devices' Wi-Fi MAC addresses, in any case, with `:` or `-`.
    pub macs: Vec<String>,
    /// Whether they count for `binary_sensor.adult_home`.
    #[serde(default = "yes")]
    pub adult: bool,
}

fn bad(msg: String) -> PluginError {
    PluginError::Config(msg)
}

fn in_range(name: &str, value: u64, min: u64, max: u64) -> Result<(), PluginError> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(bad(format!(
            "{name} must be between {min} and {max}, not {value}"
        )))
    }
}

/// `http://host` or `http://host:port`, with no path; a bare host gets `http://`.
fn normalize_host(raw: &str) -> Result<String, PluginError> {
    let host = raw.trim();
    if host.is_empty() {
        return Err(bad("host must not be empty".into()));
    }
    if host.len() >= 8 && host[..8].eq_ignore_ascii_case("https://") {
        return Err(bad(format!(
            "host `{host}`: only plain http is supported (the Deco answers on http://)"
        )));
    }
    let rest = if host.len() >= 7 && host[..7].eq_ignore_ascii_case("http://") {
        &host[7..]
    } else if host.contains("://") {
        return Err(bad(format!("host `{host}`: only plain http is supported")));
    } else {
        host
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() || rest.contains('/') || rest.contains(char::is_whitespace) {
        return Err(bad(format!(
            "host `{host}` must be an address such as 192.168.68.1, with no path"
        )));
    }
    Ok(format!("http://{rest}"))
}

/// Checks ranges, normalises `host` to `http://...` with no trailing slash (rejects `https://`
/// and any path), normalises every MAC (D54), and rejects: no people with an empty `macs`,
/// two people with the same slug, the same MAC under two people, a slug of `adult_home`.
/// Messages name the field: "people[1].macs[0]: `aa:bb` is not a MAC address".
pub fn validate(cfg: &mut DecoConfig) -> Result<(), PluginError> {
    cfg.host = normalize_host(&cfg.host)?;
    cfg.username = cfg.username.trim().to_string();
    if cfg.username.is_empty() {
        return Err(bad("username must not be empty".into()));
    }
    if cfg.password.trim().is_empty() {
        return Err(bad("password must not be empty".into()));
    }
    in_range("poll_interval_secs", cfg.poll_interval_secs, 1, 3600)?;
    in_range("consider_home_secs", cfg.consider_home_secs, 0, 86400)?;
    in_range("outage_secs", cfg.outage_secs, 60, 86400)?;
    in_range(
        "device_list_interval_secs",
        cfg.device_list_interval_secs,
        60,
        86400,
    )?;
    in_range("request_timeout_secs", cfg.request_timeout_secs, 1, 60)?;

    let mut slugs: HashMap<String, usize> = HashMap::new();
    let mut owners: HashMap<Mac, usize> = HashMap::new();
    for (i, p) in cfg.people.iter_mut().enumerate() {
        p.name = p.name.trim().to_string();
        if p.name.is_empty() {
            return Err(bad(format!("people[{i}].name must not be empty")));
        }
        let slug = slugify(&p.name);
        if slug == "adult_home" {
            return Err(bad(format!(
                "people[{i}].name: `{}` would make the entity `device_tracker.adult_home`, which is reserved",
                p.name
            )));
        }
        if slugs.insert(slug.clone(), i).is_some() {
            return Err(bad(format!(
                "people[{i}].name: another person has the same entity name `{slug}`"
            )));
        }
        if p.macs.is_empty() {
            return Err(bad(format!(
                "people[{i}].macs: {} needs at least one MAC address",
                p.name
            )));
        }
        for (j, text) in p.macs.iter_mut().enumerate() {
            let mac = Mac::parse(text).ok_or_else(|| {
                bad(format!(
                    "people[{i}].macs[{j}]: `{}` is not a MAC address",
                    text.trim()
                ))
            })?;
            if let Some(&other) = owners.get(&mac)
                && other != i
            {
                return Err(bad(format!(
                    "people[{i}].macs[{j}]: {mac} is already listed under people[{other}]"
                )));
            }
            owners.insert(mac, i);
            *text = mac.to_string();
        }
    }
    Ok(())
}

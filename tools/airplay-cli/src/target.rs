//! Turns what the user typed (`SPEAKER`) into a `Target`.
//!
//! A `SPEAKER` is either a host (`10.0.0.5`, `10.0.0.5:7000`, `kitchen.local`) or the name that
//! discovery shows (any case). Names need one discovery, which is run at most once per command.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use lar_airplay::consts::DEFAULT_PORT;
use lar_airplay::discovery::{SpeakerInfo, discover, discover_via};
use lar_airplay::{AirPlayError, SenderIdentity, SystemRandom, Target};

/// How long a lookup by name listens, unless `AIRPLAY_CLI_LOOKUP_MS` says otherwise (for tests).
const NAME_LOOKUP: Duration = Duration::from_secs(3);
/// Tests set this to a fake mDNS responder on 127.0.0.1, so a name lookup never touches the network.
pub const MDNS_DEST_ENV: &str = "AIRPLAY_CLI_MDNS_DEST";
/// Tests set this to shorten the lookup by name, in milliseconds.
const LOOKUP_MS_ENV: &str = "AIRPLAY_CLI_LOOKUP_MS";

/// How long a lookup by name listens.
fn name_lookup() -> Duration {
    std::env::var(LOOKUP_MS_ENV)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(NAME_LOOKUP, Duration::from_millis)
}

/// Runs one discovery, to the multicast group or to the address in `AIRPLAY_CLI_MDNS_DEST`.
pub async fn discover_here(timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError> {
    match std::env::var(MDNS_DEST_ENV)
        .ok()
        .and_then(|v| v.parse::<SocketAddr>().ok())
    {
        Some(dest) => discover_via(dest, timeout).await,
        None => discover(timeout).await,
    }
}

/// The address of a discovered speaker: its first IPv4 address, else its first address.
pub fn address_of(info: &SpeakerInfo) -> Option<SocketAddr> {
    let ip = info
        .addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| info.addrs.first())?;
    Some(SocketAddr::new(*ip, info.port))
}

/// True when `spec` is written as a host rather than as a speaker name.
fn looks_like_host(spec: &str) -> bool {
    if spec.parse::<SocketAddr>().is_ok() || spec.parse::<IpAddr>().is_ok() {
        return true;
    }
    // A name has spaces or no dots; a host name has dots and no spaces ("kitchen.local:7000").
    !spec.contains(char::is_whitespace) && spec.contains('.')
}

/// Splits `host[:port]`; the port defaults to 7000.
fn split_host(spec: &str) -> Result<(&str, u16), String> {
    match spec.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => {
            let port = port
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or_else(|| format!("{port:?} is not a port number"))?;
            Ok((host, port))
        }
        _ => Ok((spec, DEFAULT_PORT)),
    }
}

/// Finds the address of a host, as written.
async fn resolve_host(spec: &str) -> Result<SocketAddr, String> {
    if let Ok(addr) = spec.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(ip) = spec.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_PORT));
    }
    let (host, port) = split_host(spec)?;
    let found: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("can't find the host {host}: {e}"))?
        .collect();
    found
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| found.first())
        .copied()
        .ok_or_else(|| format!("the host {host} has no address"))
}

/// What a lookup found: the target, and the discovery record when it came from a name.
pub struct Resolved {
    /// Where to connect.
    pub target: Target,
    /// The speaker's DNS-SD record, when the speaker was found by name.
    pub info: Option<SpeakerInfo>,
}

/// Looks up the names in `specs` (one discovery in all, and only when a name is there) and the hosts.
/// Each answer is separate, so one bad speaker does not hide the others.
pub async fn resolve_all(specs: &[String]) -> Vec<Result<Resolved, String>> {
    let mut found: Option<Result<Vec<SpeakerInfo>, String>> = None;
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        if looks_like_host(spec) {
            out.push(resolve_host(spec).await.map(|addr| Resolved {
                target: Target {
                    name: spec.clone(),
                    addr,
                },
                info: None,
            }));
            continue;
        }
        if found.is_none() {
            found = Some(
                discover_here(name_lookup())
                    .await
                    .map_err(|e| format!("discovery failed: {e}")),
            );
        }
        let list = match found.as_ref() {
            Some(Ok(list)) => list.as_slice(),
            Some(Err(e)) => {
                out.push(Err(e.clone()));
                continue;
            }
            None => &[],
        };
        out.push(by_name(spec, list));
    }
    out
}

/// Picks the speaker called `name` (any case) out of `list`.
fn by_name(name: &str, list: &[SpeakerInfo]) -> Result<Resolved, String> {
    let Some(info) = list.iter().find(|s| s.name.eq_ignore_ascii_case(name)) else {
        let mut names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        names.sort_unstable();
        return Err(if names.is_empty() {
            format!(
                "no speaker called {name:?}: discovery found no speakers; \
                 give the address instead, for example 192.168.1.20 or 192.168.1.20:7000"
            )
        } else {
            format!(
                "no speaker called {name:?}; the speakers found are: {}",
                names.join(", ")
            )
        });
    };
    let addr = address_of(info).ok_or_else(|| format!("{} has no address", info.name))?;
    Ok(Resolved {
        target: Target {
            name: info.name.clone(),
            addr,
        },
        info: Some(info.clone()),
    })
}

/// The identity and randomness of a real run.
pub fn session_config() -> lar_airplay::session::SessionConfig {
    let rng = std::sync::Arc::new(SystemRandom);
    lar_airplay::session::SessionConfig {
        identity: SenderIdentity::random(&*rng),
        rng,
        timing: lar_airplay::session::SessionTiming::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speaker(name: &str) -> SpeakerInfo {
        SpeakerInfo {
            name: name.to_string(),
            host: format!("{name}.local"),
            addrs: vec!["10.0.0.9".parse().unwrap()],
            port: 7000,
            device_id: String::new(),
            model: "AudioAccessory5,1".into(),
            os_version: None,
            source_version: None,
            features: 0,
            flags: 0,
            acl: None,
        }
    }

    #[test]
    fn hosts_and_names_are_told_apart() {
        for host in ["10.0.0.5", "10.0.0.5:7000", "[::1]:7000", "kitchen.local"] {
            assert!(looks_like_host(host), "{host}");
        }
        for name in ["Kitchen", "Living Room", "master bath"] {
            assert!(!looks_like_host(name), "{name}");
        }
    }

    #[test]
    fn a_port_is_split_off() {
        assert_eq!(
            split_host("kitchen.local:7001"),
            Ok(("kitchen.local", 7001))
        );
        assert_eq!(split_host("kitchen.local"), Ok(("kitchen.local", 7000)));
        assert!(split_host("kitchen.local:x").is_err());
        assert!(split_host("kitchen.local:0").is_err());
    }

    #[test]
    fn a_name_matches_without_regard_to_case() {
        let list = [speaker("Kitchen"), speaker("Living Room")];
        let hit = by_name("living ROOM", &list).unwrap();
        assert_eq!(hit.target.name, "Living Room");
        assert_eq!(hit.target.addr, "10.0.0.9:7000".parse().unwrap());
    }

    #[test]
    fn an_unknown_name_lists_the_names_found() {
        let list = [speaker("Master"), speaker("Kitchen")];
        let Err(message) = by_name("Garage", &list) else {
            panic!("found a speaker that is not there")
        };
        assert!(message.contains("Kitchen, Master"), "{message}");
        let Err(none) = by_name("Garage", &[]) else {
            panic!("found a speaker in an empty list")
        };
        assert!(none.contains("no speakers"), "{none}");
    }
}

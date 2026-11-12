//! Who is home: the rules of D49-D51 with no clock and no I/O (Phase 4 plan section 5.5).
//! Every method is given the time. Bodies: card PS.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use lar_plugin_api::slugify;
use serde::{Deserialize, Serialize};

use crate::config::PersonConfig;
use crate::model::{Client, Connection, Mac};

/// A tracker's state, as published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    /// Seen in a working poll.
    Home,
    /// Gone for longer than the grace period.
    NotHome,
    /// Not known yet.
    Unknown,
    /// The Deco has not answered for too long.
    Unavailable,
}

impl Where {
    /// `home`, `not_home`, `unknown` or `unavailable`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Where::Home => "home",
            Where::NotHome => "not_home",
            Where::Unknown => "unknown",
            Where::Unavailable => "unavailable",
        }
    }
}

/// What is known about one person, saved in kv (D50).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// When a poll last found one of their devices online.
    pub last_seen: jiff::Timestamp,
    /// The device found.
    pub mac: Mac,
    /// Its IP address.
    pub ip: Option<String>,
    /// The name of the Deco unit it was on.
    pub unit: Option<String>,
    /// How it was connected (a label such as `5 GHz`).
    pub connection: Option<String>,
}

/// The kv value under key `presence`: person slug to [`Seen`].
pub type Saved = BTreeMap<String, Seen>;

/// One person's published view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracker {
    /// The entity id suffix.
    pub slug: String,
    /// The configured name.
    pub name: String,
    /// Whether they count for `adult_home`.
    pub adult: bool,
    /// Home, away, unknown or unavailable.
    pub state: Where,
    /// The last sighting, if any.
    pub seen: Option<Seen>,
    /// Set only while `NotHome`: when they were last seen.
    pub away_since: Option<jiff::Timestamp>,
}

/// Everything the plugin publishes from presence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// One per configured person, in config order.
    pub trackers: Vec<Tracker>,
    /// `Home` means on and `NotHome` means off.
    pub adult_home: Where,
    /// Devices online in the last poll; `None` when unavailable.
    pub online: Option<usize>,
}

/// One configured person, with their MACs already parsed.
#[derive(Debug)]
struct Person {
    slug: String,
    name: String,
    adult: bool,
    macs: Vec<Mac>,
}

/// The rules of D49-D51, with no clock and no I/O: every method gets the time.
#[derive(Debug)]
pub struct Presence {
    people: Vec<Person>,
    consider_home: Duration,
    outage: Duration,
    saved: Saved,
    first_ok: Option<jiff::Timestamp>,
    last_ok: Option<jiff::Timestamp>,
    /// Slugs of the people found online in the latest poll.
    seen_now: BTreeSet<String>,
    /// Devices online in the latest poll.
    online: usize,
    /// The set of people seen at the previous `take_saved`.
    seen_at_last_take: BTreeSet<String>,
}

/// Same text as `Connection::label`; kept here so these rules do not wait on card PA.
fn connection_label(c: &Connection) -> String {
    match c {
        Connection::Wired => "wired".to_string(),
        Connection::Band2_4 => "2.4 GHz".to_string(),
        Connection::Band5 => "5 GHz".to_string(),
        Connection::Band6 => "6 GHz".to_string(),
        Connection::Other(s) => s.clone(),
    }
}

impl Presence {
    /// Starts from what was saved before the restart.
    pub fn new(
        people: &[PersonConfig],
        consider_home: Duration,
        outage: Duration,
        mut saved: Saved,
    ) -> Self {
        let people: Vec<Person> = people
            .iter()
            .map(|p| Person {
                slug: slugify(&p.name),
                name: p.name.clone(),
                adult: p.adult,
                // Config validation has already normalised the MACs; skip any that fail.
                macs: p.macs.iter().filter_map(|m| Mac::parse(m)).collect(),
            })
            .collect();
        // Forget people who are no longer in the config.
        saved.retain(|slug, _| people.iter().any(|p| &p.slug == slug));
        Presence {
            people,
            consider_home,
            outage,
            saved,
            first_ok: None,
            last_ok: None,
            seen_now: BTreeSet::new(),
            online: 0,
            seen_at_last_take: BTreeSet::new(),
        }
    }

    /// A successful poll at `at` with these clients (all units together, already de-duplicated).
    /// `unit_names` maps a unit's MAC to its display name.
    pub fn observe(
        &mut self,
        at: jiff::Timestamp,
        clients: &[Client],
        unit_names: &BTreeMap<Mac, String>,
    ) {
        // Rank of a unit in `unit_names` order; clients on unknown units come last.
        let rank = |c: &Client| -> usize {
            c.unit
                .and_then(|u| unit_names.keys().position(|k| *k == u))
                .unwrap_or(usize::MAX)
        };
        // For each online MAC, the client from the first-ranked unit (first listed on a tie).
        let mut best: BTreeMap<Mac, &Client> = BTreeMap::new();
        for c in clients.iter().filter(|c| c.online) {
            match best.get(&c.mac) {
                Some(old) if rank(old) <= rank(c) => {}
                _ => {
                    best.insert(c.mac, c);
                }
            }
        }
        self.online = best.len();
        self.seen_now.clear();
        for p in &self.people {
            let Some(c) = p.macs.iter().find_map(|m| best.get(m)) else {
                continue;
            };
            self.seen_now.insert(p.slug.clone());
            self.saved.insert(
                p.slug.clone(),
                Seen {
                    last_seen: at,
                    mac: c.mac,
                    ip: c.ip.clone(),
                    unit: c.unit.and_then(|u| unit_names.get(&u).cloned()),
                    connection: Some(connection_label(&c.connection)),
                },
            );
        }
        self.first_ok.get_or_insert(at);
        self.last_ok = Some(at);
    }

    /// The state at `now`.
    pub fn snapshot(&self, now: jiff::Timestamp) -> Snapshot {
        let (Some(first_ok), Some(last_ok)) = (self.first_ok, self.last_ok) else {
            return self.unknown_snapshot();
        };
        let unavailable = secs_between(last_ok, now) >= self.outage.as_secs_f64();
        let consider = self.consider_home.as_secs_f64();
        let trackers: Vec<Tracker> = self
            .people
            .iter()
            .map(|p| {
                let seen = self.saved.get(&p.slug).cloned();
                // D49: always judged at the time of the last working poll, never at `now`.
                let (state, away_since) = if unavailable {
                    (Where::Unavailable, None)
                } else if self.seen_now.contains(&p.slug) {
                    (Where::Home, None)
                } else if let Some(s) = &seen {
                    if secs_between(s.last_seen, last_ok) >= consider {
                        (Where::NotHome, Some(s.last_seen))
                    } else {
                        (Where::Home, None)
                    }
                } else if secs_between(first_ok, last_ok) >= consider {
                    (Where::NotHome, None)
                } else {
                    (Where::Unknown, None)
                };
                Tracker {
                    slug: p.slug.clone(),
                    name: p.name.clone(),
                    adult: p.adult,
                    state,
                    seen,
                    away_since,
                }
            })
            .collect();
        let adult_home = adult_home(&trackers);
        Snapshot {
            trackers,
            adult_home,
            online: if unavailable { None } else { Some(self.online) },
        }
    }

    /// What to save; the flag is true when the set of people seen in the last poll changed
    /// since the previous call to `take_saved`.
    pub fn take_saved(&mut self) -> (Saved, bool) {
        let changed = self.seen_now != self.seen_at_last_take;
        self.seen_at_last_take = self.seen_now.clone();
        (self.saved.clone(), changed)
    }

    /// Whether anything has been observed yet (nothing is published before, D50).
    pub fn has_observed(&self) -> bool {
        self.last_ok.is_some()
    }

    /// Before the first poll: nobody is known, and only saved sightings are shown.
    fn unknown_snapshot(&self) -> Snapshot {
        let trackers: Vec<Tracker> = self
            .people
            .iter()
            .map(|p| Tracker {
                slug: p.slug.clone(),
                name: p.name.clone(),
                adult: p.adult,
                state: Where::Unknown,
                seen: self.saved.get(&p.slug).cloned(),
                away_since: None,
            })
            .collect();
        let adult_home = adult_home(&trackers);
        Snapshot {
            trackers,
            adult_home,
            online: None,
        }
    }
}

/// Seconds from `a` to `b` (negative when `b` is earlier).
fn secs_between(a: jiff::Timestamp, b: jiff::Timestamp) -> f64 {
    b.duration_since(a).as_secs_f64()
}

/// D51: on if any adult is home; off if all are away; else unavailable beats unknown.
fn adult_home(trackers: &[Tracker]) -> Where {
    let adults: Vec<Where> = trackers
        .iter()
        .filter(|t| t.adult)
        .map(|t| t.state)
        .collect();
    if adults.contains(&Where::Home) {
        Where::Home
    } else if !adults.is_empty() && adults.iter().all(|w| *w == Where::NotHome) {
        Where::NotHome
    } else if adults.contains(&Where::Unavailable) {
        Where::Unavailable
    } else {
        Where::Unknown
    }
}

//! Who is home: the rules of D49-D51 with no clock and no I/O (Phase 4 plan section 5.5).
//! Every method is given the time. Bodies: card PS.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::PersonConfig;
use crate::model::{Client, Mac};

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
        todo!("card PS")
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

/// The rules of D49-D51, with no clock and no I/O: every method gets the time.
#[derive(Debug)]
pub struct Presence {
    // Filled in by card PS: people, durations, saved, first_ok, last_ok, the latest poll.
    _private: (),
}

impl Presence {
    /// Starts from what was saved before the restart.
    pub fn new(
        _people: &[PersonConfig],
        _consider_home: Duration,
        _outage: Duration,
        _saved: Saved,
    ) -> Self {
        todo!("card PS")
    }

    /// A successful poll at `at` with these clients (all units together, already de-duplicated).
    /// `unit_names` maps a unit's MAC to its display name.
    pub fn observe(
        &mut self,
        _at: jiff::Timestamp,
        _clients: &[Client],
        _unit_names: &BTreeMap<Mac, String>,
    ) {
        todo!("card PS")
    }

    /// The state at `now`.
    pub fn snapshot(&self, _now: jiff::Timestamp) -> Snapshot {
        todo!("card PS")
    }

    /// What to save; the flag is true when the set of people seen in the last poll changed
    /// since the previous call to `take_saved`.
    pub fn take_saved(&mut self) -> (Saved, bool) {
        todo!("card PS")
    }

    /// Whether anything has been observed yet (nothing is published before, D50).
    pub fn has_observed(&self) -> bool {
        todo!("card PS")
    }
}

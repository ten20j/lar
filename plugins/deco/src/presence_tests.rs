//! Tests of the rules in `presence.rs`: D49 (home and away), D50 (restarts), D51 (`adult_home`).

use std::collections::BTreeMap;
use std::time::Duration;

use crate::config::PersonConfig;
use crate::model::{Client, Connection, Mac};
use crate::presence::{Presence, Saved, Seen, Snapshot, Where};

const A: &str = "aa:00:00:00:00:01";
const B: &str = "aa:00:00:00:00:02";
const C: &str = "aa:00:00:00:00:03";
const D: &str = "aa:00:00:00:00:04";
const E: &str = "aa:00:00:00:00:05";
const UNIT1: &str = "bb:00:00:00:00:01";
const UNIT2: &str = "bb:00:00:00:00:02";

fn t0() -> jiff::Timestamp {
    "2026-11-11T08:00:00Z".parse().unwrap()
}

fn at(secs: i64) -> jiff::Timestamp {
    t0() + jiff::SignedDuration::from_secs(secs)
}

fn mac(s: &str) -> Mac {
    Mac::parse(s).unwrap()
}

fn person(name: &str, macs: &[&str], adult: bool) -> PersonConfig {
    PersonConfig {
        name: name.to_string(),
        macs: macs.iter().map(|m| m.to_string()).collect(),
        adult,
    }
}

fn people() -> Vec<PersonConfig> {
    vec![
        person("Jim", &[A], true),
        person("Stacy", &[B, C], true),
        person("Halmi", &[D], true),
        person("Kid", &[E], false),
    ]
}

fn units() -> BTreeMap<Mac, String> {
    BTreeMap::from([
        (mac(UNIT1), "Living room".to_string()),
        (mac(UNIT2), "Bedroom".to_string()),
    ])
}

fn client(m: &str, online: bool, unit: &str) -> Client {
    Client {
        mac: mac(m),
        name: String::new(),
        ip: Some(format!("192.168.68.{}", m.len())),
        online,
        connection: Connection::Band5,
        interface: "main".to_string(),
        unit: Some(mac(unit)),
    }
}

fn on(m: &str) -> Client {
    client(m, true, UNIT1)
}

fn new_presence(saved: Saved) -> Presence {
    Presence::new(
        &people(),
        Duration::from_secs(600),
        Duration::from_secs(600),
        saved,
    )
}

fn states(s: &Snapshot) -> Vec<Where> {
    s.trackers.iter().map(|t| t.state).collect()
}

fn seen_at(secs: i64, m: &str) -> Seen {
    Seen {
        last_seen: at(secs),
        mac: mac(m),
        ip: None,
        unit: None,
        connection: None,
    }
}

/// One step of the table: a poll at a time with these online devices, then the expected states
/// of Jim, Stacy, Halmi and Kid and of `adult_home`, judged at the same time.
struct Row {
    secs: i64,
    online: &'static [&'static str],
    expect: [Where; 4],
    adult_home: Where,
}

use Where::{Home, NotHome, Unknown};

#[test]
fn table_of_polls() {
    let rows = [
        // 2: the first poll sees Jim and Stacy.
        Row {
            secs: 0,
            online: &[A, B],
            expect: [Home, Home, Unknown, Unknown],
            adult_home: Home,
        },
        // 3: Stacy is gone for 30 s only.
        Row {
            secs: 30,
            online: &[A],
            expect: [Home, Home, Unknown, Unknown],
            adult_home: Home,
        },
        // 4: one second short of the grace period, then exactly at it.
        Row {
            secs: 599,
            online: &[A],
            expect: [Home, Home, Unknown, Unknown],
            adult_home: Home,
        },
        Row {
            secs: 600,
            online: &[A],
            expect: [Home, NotHome, NotHome, NotHome],
            adult_home: Home,
        },
        // 5: Stacy's second device brings her home at once.
        Row {
            secs: 630,
            online: &[A, C],
            expect: [Home, Home, NotHome, NotHome],
            adult_home: Home,
        },
    ];
    let mut p = new_presence(Saved::new());
    assert!(!p.has_observed(), "row 1: nothing observed yet");
    for row in rows {
        let clients: Vec<Client> = row.online.iter().map(|m| on(m)).collect();
        p.observe(at(row.secs), &clients, &units());
        assert!(p.has_observed());
        let s = p.snapshot(at(row.secs));
        assert_eq!(states(&s), row.expect, "states at +{} s", row.secs);
        assert_eq!(
            s.adult_home, row.adult_home,
            "adult_home at +{} s",
            row.secs
        );
        assert_eq!(s.online, Some(row.online.len()));
    }
}

#[test]
fn away_since_is_last_seen_and_only_while_not_home() {
    let mut p = new_presence(Saved::new());
    p.observe(at(0), &[on(A), on(B)], &units());
    p.observe(at(600), &[on(A)], &units());
    let s = p.snapshot(at(600));
    let stacy = &s.trackers[1];
    assert_eq!(stacy.state, NotHome);
    assert_eq!(stacy.away_since, Some(t0()));
    assert_eq!(s.trackers[0].away_since, None);
    p.observe(at(630), &[on(A), on(C)], &units());
    assert_eq!(p.snapshot(at(630)).trackers[1].away_since, None);
}

#[test]
fn never_seen_person_is_unknown_then_not_home_without_away_since() {
    let mut p = new_presence(Saved::new());
    p.observe(at(0), &[on(A)], &units());
    let s = p.snapshot(at(0));
    assert_eq!(s.trackers[2].state, Unknown);
    p.observe(at(599), &[on(A)], &units());
    assert_eq!(p.snapshot(at(599)).trackers[2].state, Unknown);
    p.observe(at(600), &[on(A)], &units());
    let s = p.snapshot(at(600));
    assert_eq!(s.trackers[2].state, NotHome);
    assert_eq!(s.trackers[2].away_since, None);
    assert_eq!(s.trackers[2].seen, None);
}

#[test]
fn outage_makes_unavailable_never_not_home() {
    let mut p = new_presence(Saved::new());
    p.observe(at(0), &[on(A), on(B)], &units());
    p.observe(at(60), &[on(A)], &units());
    let t1 = at(60);
    // No more polls. Up to the outage limit, nothing changes.
    let s = p.snapshot(t1 + jiff::SignedDuration::from_secs(599));
    assert_eq!(s.trackers[0].state, Home);
    assert_eq!(s.online, Some(1));
    // From the limit on, everything is unavailable, however long the outage lasts.
    for extra in [600, 601, 1200, 86_400] {
        let s = p.snapshot(t1 + jiff::SignedDuration::from_secs(extra));
        assert_eq!(states(&s), [Where::Unavailable; 4], "outage of {extra} s");
        assert_eq!(s.online, None);
        assert_eq!(s.adult_home, Where::Unavailable);
        assert!(s.trackers.iter().all(|t| t.away_since.is_none()));
    }
}

#[test]
fn poll_after_outage_judges_with_the_new_poll() {
    let mut p = new_presence(Saved::new());
    p.observe(at(0), &[on(A)], &units());
    // The Deco is silent for 20 minutes; then a poll without Jim.
    p.observe(at(1200), &[on(B)], &units());
    let s = p.snapshot(at(1200));
    // 1200 s since Jim was last seen is at least 600 s: away at once.
    assert_eq!(s.trackers[0].state, NotHome);
    assert_eq!(s.trackers[0].away_since, Some(t0()));
    assert_eq!(s.trackers[1].state, Home);

    // A poll that does see him, after an outage, brings him home.
    p.observe(at(2400), &[on(A)], &units());
    assert_eq!(p.snapshot(at(2400)).trackers[0].state, Home);
}

#[test]
fn a_short_gap_between_polls_keeps_the_grace_period() {
    let mut p = new_presence(Saved::new());
    p.observe(at(0), &[on(A)], &units());
    // The next poll comes 400 s later (slow Deco) and misses Jim: 400 < 600.
    p.observe(at(400), &[], &units());
    assert_eq!(p.snapshot(at(400)).trackers[0].state, Home);
}

#[test]
fn adult_home_rules() {
    // All adults away: off, whatever the child does.
    let saved: Saved = BTreeMap::from([
        ("jim".to_string(), seen_at(-1000, A)),
        ("stacy".to_string(), seen_at(-1000, B)),
        ("halmi".to_string(), seen_at(-1000, D)),
    ]);
    let mut p = new_presence(saved);
    p.observe(at(0), &[on(E)], &units());
    let s = p.snapshot(at(0));
    assert_eq!(states(&s), [NotHome, NotHome, NotHome, Home]);
    assert_eq!(s.adult_home, NotHome);

    // One adult still unknown and nobody home: unknown.
    let saved: Saved = BTreeMap::from([
        ("jim".to_string(), seen_at(-1000, A)),
        ("stacy".to_string(), seen_at(-1000, B)),
    ]);
    let mut p = new_presence(saved);
    p.observe(at(0), &[], &units());
    let s = p.snapshot(at(0));
    assert_eq!(states(&s), [NotHome, NotHome, Unknown, Unknown]);
    assert_eq!(s.adult_home, Unknown);

    // One adult home beats an unknown one.
    p.observe(at(30), &[on(A)], &units());
    assert_eq!(p.snapshot(at(30)).adult_home, Home);

    // One unavailable and none home: unavailable (an outage makes all of them so).
    let s = p.snapshot(at(30 + 600));
    assert_eq!(s.adult_home, Where::Unavailable);
}

#[test]
fn restart_keeps_the_grace_period() {
    // Jim was last seen 5 minutes before the restart; the first poll does not see him.
    let saved: Saved = BTreeMap::from([("jim".to_string(), seen_at(-300, A))]);
    let mut p = new_presence(saved);
    assert!(!p.has_observed());
    // Before the first poll nothing is concluded.
    assert_eq!(p.snapshot(at(0)).trackers[0].state, Unknown);

    p.observe(at(0), &[], &units());
    assert_eq!(p.snapshot(at(0)).trackers[0].state, Home);
    p.observe(at(299), &[], &units());
    assert_eq!(p.snapshot(at(299)).trackers[0].state, Home);
    p.observe(at(300), &[], &units());
    let s = p.snapshot(at(300));
    assert_eq!(s.trackers[0].state, NotHome);
    assert_eq!(s.trackers[0].away_since, Some(at(-300)));
}

#[test]
fn offline_clients_are_not_seen() {
    let mut p = new_presence(Saved::new());
    p.observe(at(0), &[client(A, false, UNIT1), on(B)], &units());
    let s = p.snapshot(at(0));
    assert_eq!(s.trackers[0].state, Unknown);
    assert_eq!(s.trackers[0].seen, None);
    assert_eq!(s.trackers[1].state, Home);
    assert_eq!(s.online, Some(1));
}

#[test]
fn same_mac_from_two_units_counts_once_and_first_unit_wins() {
    let mut p = new_presence(Saved::new());
    // The second unit's copy comes first in the list, but the first unit in `units()` wins.
    p.observe(
        at(0),
        &[client(A, true, UNIT2), client(A, true, UNIT1), on(B)],
        &units(),
    );
    let s = p.snapshot(at(0));
    assert_eq!(s.online, Some(2));
    assert_eq!(
        s.trackers[0].seen.as_ref().unwrap().unit.as_deref(),
        Some("Living room")
    );
}

#[test]
fn take_saved_reports_changes_of_the_seen_set() {
    let mut p = new_presence(Saved::new());
    // Nothing seen yet: nothing to save.
    p.observe(at(0), &[], &units());
    assert!(!p.take_saved().1);
    // Jim appears.
    p.observe(at(30), &[on(A)], &units());
    let (saved, changed) = p.take_saved();
    assert!(changed);
    assert_eq!(saved["jim"].last_seen, at(30));
    // The same set again: no change, though the saved time moves on.
    p.observe(at(60), &[on(A)], &units());
    let (saved, changed) = p.take_saved();
    assert!(!changed);
    assert_eq!(saved["jim"].last_seen, at(60));
    assert!(!p.take_saved().1);
    // Someone joins, then someone leaves.
    p.observe(at(90), &[on(A), on(B)], &units());
    assert!(p.take_saved().1);
    p.observe(at(120), &[on(B)], &units());
    let (saved, changed) = p.take_saved();
    assert!(changed);
    // Jim stays in the saved data with his last sighting.
    assert_eq!(saved["jim"].last_seen, at(90));
}

#[test]
fn attributes_follow_the_last_poll_that_saw_the_person() {
    let mut p = new_presence(Saved::new());
    let mut jim = client(A, true, UNIT1);
    jim.ip = Some("192.168.68.20".to_string());
    p.observe(at(0), &[jim.clone()], &units());
    let seen = p.snapshot(at(0)).trackers[0].seen.clone().unwrap();
    assert_eq!(seen.mac, mac(A));
    assert_eq!(seen.ip.as_deref(), Some("192.168.68.20"));
    assert_eq!(seen.unit.as_deref(), Some("Living room"));
    assert_eq!(seen.connection.as_deref(), Some("5 GHz"));

    // He roams to the other unit, gets a new address and joins on 2.4 GHz.
    jim.unit = Some(mac(UNIT2));
    jim.ip = Some("192.168.68.21".to_string());
    jim.connection = Connection::Band2_4;
    p.observe(at(30), &[jim], &units());
    let seen = p.snapshot(at(30)).trackers[0].seen.clone().unwrap();
    assert_eq!(seen.ip.as_deref(), Some("192.168.68.21"));
    assert_eq!(seen.unit.as_deref(), Some("Bedroom"));
    assert_eq!(seen.connection.as_deref(), Some("2.4 GHz"));
    assert_eq!(seen.last_seen, at(30));

    // A poll that misses him keeps the old sighting.
    p.observe(at(60), &[], &units());
    let seen = p.snapshot(at(60)).trackers[0].seen.clone().unwrap();
    assert_eq!(seen.last_seen, at(30));
    assert_eq!(seen.unit.as_deref(), Some("Bedroom"));
}

#[test]
fn where_as_str() {
    assert_eq!(Home.as_str(), "home");
    assert_eq!(NotHome.as_str(), "not_home");
    assert_eq!(Unknown.as_str(), "unknown");
    assert_eq!(Where::Unavailable.as_str(), "unavailable");
}

#[test]
fn saved_people_no_longer_in_config_are_dropped() {
    let saved: Saved = BTreeMap::from([("gone".to_string(), seen_at(0, A))]);
    let mut p = new_presence(saved);
    assert!(p.take_saved().0.is_empty());
}

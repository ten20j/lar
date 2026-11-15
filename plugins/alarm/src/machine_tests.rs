//! Exact tests for the alarm machine (card MA, tests 1 to 21).

use std::collections::{BTreeMap, BTreeSet};

use jiff::{SignedDuration, Timestamp};
use lar_plugin_api::EntityId;
use serde_json::json;

use super::{Input, Machine, Outcome, Phase, Reading, View};
use crate::config::{AlarmConfig, Mode};

/// A view over plain maps.
#[derive(Default)]
pub(super) struct MapView {
    pub readings: BTreeMap<EntityId, Reading>,
    pub tampers: BTreeSet<EntityId>,
    pub names: BTreeMap<EntityId, String>,
}

impl View for MapView {
    fn reading(&self, sensor: &EntityId) -> Reading {
        self.readings
            .get(sensor)
            .copied()
            .unwrap_or(Reading::Missing)
    }
    fn tampered(&self, tamper: &EntityId) -> bool {
        self.tampers.contains(tamper)
    }
    fn name(&self, entity: &EntityId) -> String {
        self.names
            .get(entity)
            .cloned()
            .unwrap_or_else(|| entity.to_string())
    }
}

pub(super) fn id(s: &str) -> EntityId {
    EntityId::new(s).expect("a valid test entity id")
}

pub(super) fn t0() -> Timestamp {
    "2026-11-14T10:00:00Z".parse().expect("a valid timestamp")
}

pub(super) fn at(secs: i64) -> Timestamp {
    t0() + SignedDuration::from_secs(secs)
}

/// Away 60/60, home 0/0; F front, S slider, G garage (away only), T = F's tamper.
pub(super) fn config(policy: &str, slider_instant: bool) -> AlarmConfig {
    let cfg: AlarmConfig = serde_json::from_value(json!({
        "modes": {"away": {"exit_delay_secs": 60, "entry_delay_secs": 60}, "home": {}},
        "open_sensors": policy,
        "sensors": [
            {"entity": "binary_sensor.front_door", "tamper": "binary_sensor.front_door_tamper"},
            {"entity": "binary_sensor.slider", "instant": slider_instant},
            {"entity": "binary_sensor.garage", "modes": ["away"]},
        ],
    }))
    .expect("a valid test config");
    cfg.validate().expect("a valid test config");
    cfg
}

pub(super) fn f() -> EntityId {
    id("binary_sensor.front_door")
}
pub(super) fn s() -> EntityId {
    id("binary_sensor.slider")
}
pub(super) fn g() -> EntityId {
    id("binary_sensor.garage")
}
pub(super) fn tamper() -> EntityId {
    id("binary_sensor.front_door_tamper")
}

/// A machine, its config and a house, driven by seconds since `t0`.
struct Rig {
    cfg: AlarmConfig,
    view: MapView,
    m: Machine,
}

impl Rig {
    fn new(policy: &str, slider_instant: bool) -> Rig {
        let mut view = MapView::default();
        for e in [f(), s(), g()] {
            view.readings.insert(e, Reading::Closed);
        }
        view.names.insert(f(), "Front door".to_string());
        view.names.insert(s(), "Slider".to_string());
        view.names.insert(g(), "Garage side door".to_string());
        Rig {
            cfg: config(policy, slider_instant),
            view,
            m: Machine::new(t0()),
        }
    }

    fn step(&mut self, input: Input<'_>, secs: i64) -> Outcome {
        self.m.step(&self.cfg, &self.view, input, at(secs))
    }

    fn arm(&mut self, mode: Mode, secs: i64) -> Outcome {
        self.step(
            Input::Arm {
                mode,
                force: false,
                by: "test",
            },
            secs,
        )
    }

    fn set(&mut self, door: &EntityId, to: Reading, secs: i64) -> Outcome {
        let from = self.view.reading(door);
        self.view.readings.insert(door.clone(), to);
        self.step(
            Input::Sensor {
                entity: door,
                from,
                to,
            },
            secs,
        )
    }

    fn deadline(&mut self, secs: i64) -> Outcome {
        self.step(Input::Deadline, secs)
    }

    fn attrs(&self) -> serde_json::Value {
        serde_json::Value::Object(self.m.attributes(&self.cfg, &self.view))
    }
}

fn bypassed(r: &Rig) -> Vec<&str> {
    r.m.bypassed.iter().map(|e| e.as_str()).collect()
}

#[test]
fn t01_new_is_disarmed_with_golden_attributes() {
    let r = Rig::new("bypass", false);
    assert_eq!(r.m.state(), "disarmed");
    assert_eq!(r.m.phase, Phase::Disarmed);
    assert_eq!(
        r.attrs(),
        json!({
            "mode": null,
            "modes": ["home", "away"],
            "until": null,
            "changed_by": null,
            "triggered_by": null,
            "triggered_by_name": null,
            "open_sensors": [],
            "bypassed": [],
            "unavailable_sensors": [],
            "last_arm_failure": null,
            "last_arm_failure_at": null,
            "last_event": null,
            "last_event_at": null,
            "open_sensor_policy": "bypass",
            "auto_arm_switch": "switch.security_auto_arm",
            "code_arm_required": false,
            "code_format": null,
            "supported_features": 11,
        })
    );
}

#[test]
fn t02_arm_away_runs_the_exit_delay() {
    let mut r = Rig::new("bypass", false);
    assert_eq!(r.arm(Mode::Away, 0), Outcome::Changed);
    assert_eq!(r.m.state(), "arming");
    assert_eq!(r.m.until, Some(at(60)));
    assert_eq!(r.m.changed_by.as_deref(), Some("test"));
    assert_eq!(r.deadline(59), Outcome::Unchanged);
    assert_eq!(r.m.state(), "arming");
    assert_eq!(r.deadline(60), Outcome::Changed);
    assert_eq!(r.m.state(), "armed_away");
    assert_eq!(r.m.until, None);
}

#[test]
fn t03_arm_home_is_immediate() {
    let mut r = Rig::new("bypass", false);
    assert_eq!(r.arm(Mode::Home, 0), Outcome::Changed);
    assert_eq!(r.m.state(), "armed_home");
    assert_eq!(r.m.until, None);
}

#[test]
fn t04_open_door_is_bypassed_until_it_closes() {
    let mut r = Rig::new("bypass", false);
    r.set(&f(), Reading::Open, -5);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    assert_eq!(r.m.state(), "armed_away");
    assert_eq!(bypassed(&r), ["binary_sensor.front_door"]);
    // An open bypassed door is ignored; closing it makes it watched again.
    assert_eq!(r.set(&f(), Reading::Closed, 100), Outcome::Changed);
    assert!(r.m.bypassed.is_empty());
    r.set(&f(), Reading::Open, 200);
    assert_eq!(r.m.state(), "pending");
}

#[test]
fn t05_door_closed_by_the_end_of_the_delay_is_not_bypassed() {
    let mut r = Rig::new("bypass", false);
    r.set(&f(), Reading::Open, -5);
    r.arm(Mode::Away, 0);
    r.set(&f(), Reading::Closed, 30);
    r.deadline(60);
    assert_eq!(r.m.state(), "armed_away");
    assert!(r.m.bypassed.is_empty());
}

#[test]
fn t06_refuse_policy() {
    let mut r = Rig::new("refuse", false);
    r.set(&f(), Reading::Open, -5);
    let out = r.arm(Mode::Home, 0);
    assert_eq!(out, Outcome::Refused("Front door is open".to_string()));
    assert_eq!(r.m.state(), "disarmed");
    assert_eq!(
        r.m.last_arm_failure,
        Some(("Couldn't arm home: Front door is open".to_string(), at(0)))
    );
    // Two open doors are named together.
    r.set(&g(), Reading::Open, 1);
    assert_eq!(
        r.arm(Mode::Away, 2),
        Outcome::Changed,
        "the exit delay starts; doors are checked at its end"
    );
    r.step(Input::Disarm { by: "test" }, 3);
    r.set(&s(), Reading::Open, 4);
    assert_eq!(
        r.arm(Mode::Home, 5),
        Outcome::Refused("Front door and Slider are open".to_string())
    );
    r.set(&s(), Reading::Closed, 6);
    r.set(&g(), Reading::Closed, 6);
    // Force overrides.
    let out = r.step(
        Input::Arm {
            mode: Mode::Home,
            force: true,
            by: "test",
        },
        10,
    );
    assert_eq!(out, Outcome::Changed);
    assert_eq!(r.m.state(), "armed_home");
    assert_eq!(bypassed(&r), ["binary_sensor.front_door"]);
}

#[test]
fn t06b_refuse_at_the_end_of_the_exit_delay() {
    let mut r = Rig::new("refuse", false);
    assert_eq!(r.arm(Mode::Away, 0), Outcome::Changed);
    r.set(&f(), Reading::Open, 30);
    assert_eq!(r.deadline(60), Outcome::Changed);
    assert_eq!(r.m.state(), "disarmed");
    assert_eq!(r.m.until, None);
    assert_eq!(
        r.m.last_arm_failure,
        Some(("Couldn't arm away: Front door is open".to_string(), at(60)))
    );
}

#[test]
fn t06c_force_survives_the_exit_delay() {
    let mut r = Rig::new("refuse", false);
    r.step(
        Input::Arm {
            mode: Mode::Away,
            force: true,
            by: "test",
        },
        0,
    );
    r.set(&f(), Reading::Open, 30);
    r.deadline(60);
    assert_eq!(r.m.state(), "armed_away");
    assert_eq!(bypassed(&r), ["binary_sensor.front_door"]);
}

#[test]
fn t07_entry_delay_then_trigger_then_back_to_armed() {
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    assert_eq!(r.set(&f(), Reading::Open, 100), Outcome::Changed);
    assert_eq!(r.m.state(), "pending");
    assert_eq!(r.m.until, Some(at(160)));
    assert_eq!(r.deadline(160), Outcome::Changed);
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(r.m.triggered_by, Some(f()));
    assert_eq!(r.m.until, Some(at(160 + 30 * 60)));
    assert_eq!(r.deadline(160 + 30 * 60), Outcome::Changed);
    assert_eq!(r.m.state(), "armed_away");
    // The door is still open, so it is bypassed now.
    assert_eq!(bypassed(&r), ["binary_sensor.front_door"]);
}

#[test]
fn t08_home_mode_triggers_at_once() {
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Home, 0);
    r.set(&s(), Reading::Open, 5);
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(r.m.triggered_by, Some(s()));
    assert_eq!(r.m.until, Some(at(5 + 1800)));
}

#[test]
fn t09_instant_door_skips_the_entry_delay() {
    let mut r = Rig::new("bypass", true);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    r.set(&s(), Reading::Open, 70);
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(r.m.triggered_by, Some(s()));

    let mut r = Rig::new("bypass", true);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    r.set(&f(), Reading::Open, 70);
    assert_eq!(r.m.state(), "pending");
    r.set(&s(), Reading::Open, 80);
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(r.m.triggered_by, Some(s()));
}

#[test]
fn t10_unwatched_door_is_ignored() {
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Home, 0);
    assert_eq!(r.set(&g(), Reading::Open, 5), Outcome::Unchanged);
    assert_eq!(r.m.state(), "armed_home");
}

#[test]
fn t11_arming_ignores_doors_but_not_tamper() {
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    assert_eq!(r.set(&f(), Reading::Open, 5), Outcome::Unchanged);
    assert_eq!(r.m.state(), "arming");
    assert_eq!(
        r.step(
            Input::Tamper {
                entity: &tamper(),
                on: true
            },
            6
        ),
        Outcome::Changed
    );
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(r.m.triggered_by, Some(tamper()));
}

#[test]
fn t12_tamper_while_disarmed_does_nothing() {
    let mut r = Rig::new("bypass", false);
    let out = r.step(
        Input::Tamper {
            entity: &tamper(),
            on: true,
        },
        5,
    );
    assert_eq!(out, Outcome::Unchanged);
    assert_eq!(r.m.state(), "disarmed");
}

#[test]
fn t13_other_doors_do_not_change_pending() {
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    r.set(&f(), Reading::Open, 100);
    let until = r.m.until;
    assert_eq!(r.set(&s(), Reading::Open, 110), Outcome::Unchanged);
    assert_eq!(r.m.state(), "pending");
    assert_eq!(r.m.until, until);
}

#[test]
fn t14_disarm_from_every_phase() {
    for phase in [
        Phase::Disarmed,
        Phase::Arming,
        Phase::Armed,
        Phase::Pending,
        Phase::Triggered,
    ] {
        let mut r = Rig::new("bypass", false);
        r.set(&g(), Reading::Open, -1);
        match phase {
            Phase::Disarmed => {}
            Phase::Arming => {
                r.arm(Mode::Away, 0);
            }
            Phase::Armed => {
                r.arm(Mode::Away, 0);
                r.deadline(60);
            }
            Phase::Pending => {
                r.arm(Mode::Away, 0);
                r.deadline(60);
                r.set(&f(), Reading::Open, 70);
            }
            Phase::Triggered => {
                r.arm(Mode::Home, 0);
                r.set(&f(), Reading::Open, 70);
            }
        }
        assert_eq!(r.m.phase, phase);
        r.step(Input::Disarm { by: "me" }, 100);
        assert_eq!(r.m.state(), "disarmed");
        assert_eq!(r.m.until, None);
        assert!(r.m.bypassed.is_empty());
        assert_eq!(r.m.mode, None);
        assert_eq!(r.m.triggered_by, None);
    }
}

#[test]
fn t15_panic_goes_back_to_where_it_was() {
    let mut r = Rig::new("bypass", false);
    assert_eq!(r.step(Input::Panic { by: "me" }, 0), Outcome::Changed);
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(r.m.mode, None);
    assert_eq!(r.m.triggered_by, None);
    let a = r.attrs();
    assert_eq!(a["triggered_by"], "panic");
    assert_eq!(a["triggered_by_name"], "Panic button");
    r.deadline(1800);
    assert_eq!(r.m.state(), "disarmed");

    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Home, 0);
    r.step(Input::Panic { by: "me" }, 10);
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(r.m.mode, Some(Mode::Home));
    r.deadline(10 + 1800);
    assert_eq!(r.m.state(), "armed_home");
}

#[test]
fn t16_arming_rules_between_phases() {
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    r.set(&f(), Reading::Open, 70);
    assert_eq!(
        r.arm(Mode::Home, 71),
        Outcome::Refused("disarm first".to_string())
    );
    r.deadline(130);
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(
        r.arm(Mode::Away, 131),
        Outcome::Refused("disarm first".to_string())
    );

    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    assert_eq!(r.arm(Mode::Away, 70), Outcome::Unchanged);
    assert_eq!(r.m.state(), "armed_away");

    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Home, 0);
    assert_eq!(r.arm(Mode::Away, 10), Outcome::Changed);
    assert_eq!(r.m.state(), "arming");
    r.deadline(70);
    assert_eq!(r.m.state(), "armed_away");
}

#[test]
fn t17_quiet_doors_never_trigger() {
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    assert_eq!(r.set(&f(), Reading::Missing, 100), Outcome::Unchanged);
    assert_eq!(r.m.state(), "armed_away");
    assert_eq!(r.attrs()["unavailable_sensors"], json!(["Front door"]));
    r.set(&f(), Reading::Open, 110);
    assert_eq!(r.m.state(), "pending");

    // An entity that does not exist is listed the same way.
    let mut r = Rig::new("bypass", false);
    r.view.readings.remove(&g());
    assert_eq!(
        r.attrs()["unavailable_sensors"],
        json!(["Garage side door"])
    );
}

#[test]
fn t18_restored() {
    let cfg_trigger = 30 * 60;
    // Arming overdue.
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    assert_eq!(r.step(Input::Restored, 500), Outcome::Changed);
    assert_eq!(r.m.state(), "armed_away");
    // Pending overdue 10 minutes: triggered, counted from the old deadline.
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    r.set(&f(), Reading::Open, 100);
    assert_eq!(r.step(Input::Restored, 160 + 600), Outcome::Changed);
    assert_eq!(r.m.state(), "triggered");
    assert_eq!(r.m.until, Some(at(160 + cfg_trigger)));
    assert_eq!(r.m.triggered_by, Some(f()));
    // Pending overdue 40 minutes: armed, with a missed entry.
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    r.set(&f(), Reading::Open, 100);
    let now = 160 + 40 * 60;
    assert_eq!(r.step(Input::Restored, now), Outcome::Changed);
    assert_eq!(r.m.state(), "armed_away");
    assert_eq!(r.m.last_event, Some(("missed_entry".to_string(), at(now))));
    assert_eq!(r.attrs()["last_event"], "missed_entry");
    // Triggered overdue.
    let mut r = Rig::new("bypass", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    r.set(&f(), Reading::Open, 100);
    r.deadline(160);
    assert_eq!(
        r.step(Input::Restored, 160 + cfg_trigger + 5),
        Outcome::Changed
    );
    assert_eq!(r.m.state(), "armed_away");
    // Not overdue, armed and disarmed: nothing.
    let mut r = Rig::new("bypass", false);
    assert_eq!(r.step(Input::Restored, 5), Outcome::Unchanged);
    r.arm(Mode::Away, 10);
    assert_eq!(r.step(Input::Restored, 20), Outcome::Unchanged);
    r.deadline(70);
    assert_eq!(r.step(Input::Restored, 9999), Outcome::Unchanged);
    assert_eq!(r.m.state(), "armed_away");
}

#[test]
fn t19_unconfigured_mode_is_refused() {
    let mut r = Rig::new("bypass", false);
    assert_eq!(
        r.arm(Mode::Night, 0),
        Outcome::Refused("night mode is not configured".to_string())
    );
    assert_eq!(r.m.state(), "disarmed");
}

#[test]
fn t20_round_trips_through_json() {
    let mut r = Rig::new("refuse", false);
    r.arm(Mode::Away, 0);
    r.deadline(60);
    r.set(&f(), Reading::Open, 70);
    r.step(Input::Disarm { by: "x" }, 71);
    r.set(&f(), Reading::Closed, 72);
    r.arm(Mode::Away, 80);
    r.deadline(140);
    r.set(&f(), Reading::Open, 150);
    for _ in 0..2 {
        let text = serde_json::to_string(&r.m).expect("serialises");
        let back: Machine = serde_json::from_str(&text).expect("parses");
        assert_eq!(back, r.m);
        r.deadline(210);
    }
    assert_eq!(r.m.state(), "triggered");
}

#[test]
fn t21_golden_attributes_for_armed_away_with_a_bypassed_door() {
    let mut r = Rig::new("bypass", false);
    r.set(&f(), Reading::Open, -5);
    r.view.readings.remove(&g());
    r.arm(Mode::Away, 0);
    r.deadline(60);
    assert_eq!(r.m.state(), "armed_away");
    assert_eq!(
        r.attrs(),
        json!({
            "mode": "away",
            "modes": ["home", "away"],
            "until": null,
            "changed_by": "test",
            "triggered_by": null,
            "triggered_by_name": null,
            "open_sensors": ["Front door"],
            "bypassed": ["Front door"],
            "unavailable_sensors": ["Garage side door"],
            "last_arm_failure": null,
            "last_arm_failure_at": null,
            "last_event": null,
            "last_event_at": null,
            "open_sensor_policy": "bypass",
            "auto_arm_switch": "switch.security_auto_arm",
            "code_arm_required": false,
            "code_format": null,
            "supported_features": 11,
        })
    );
}

//! Property tests for the alarm machine (card MA): 10,000 seeded random runs of 50 inputs each,
//! with nine invariants checked after every step. The generator is a small xorshift64 written
//! here, so no `proptest` crate is needed (D105).

use jiff::{SignedDuration, Timestamp};
use lar_plugin_api::EntityId;
use serde_json::json;

use super::machine_tests::{MapView, id, t0};
use super::{Input, Machine, Outcome, Phase, Reading};
use crate::config::{AlarmConfig, Mode};

const RUNS: u64 = 10_000;
const STEPS: usize = 50;
const DOORS: usize = 4;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, one_in: u64) -> bool {
        self.below(one_in) == 0
    }
}

fn door(i: usize) -> EntityId {
    id(&format!("binary_sensor.door{i}"))
}
fn tamper(i: usize) -> EntityId {
    id(&format!("binary_sensor.door{i}_tamper"))
}

fn reading(rng: &mut Rng) -> Reading {
    match rng.below(5) {
        0 => Reading::Missing,
        1 | 2 => Reading::Open,
        _ => Reading::Closed,
    }
}

fn random_config(rng: &mut Rng) -> AlarmConfig {
    let sensors: Vec<_> = (0..DOORS)
        .map(|i| {
            let modes = match rng.below(4) {
                0 => json!(["away"]),
                1 => json!(["home"]),
                _ => json!([]),
            };
            json!({
                "entity": door(i).as_str(),
                "modes": modes,
                "instant": rng.chance(3),
                "tamper": tamper(i).as_str(),
            })
        })
        .collect();
    let cfg: AlarmConfig = serde_json::from_value(json!({
        "modes": {
            "away": {"exit_delay_secs": 60, "entry_delay_secs": 60},
            "home": {"entry_delay_secs": if rng.chance(4) { 30 } else { 0 }},
        },
        "open_sensors": if rng.chance(2) { "refuse" } else { "bypass" },
        "sensors": sensors,
    }))
    .expect("a valid random config");
    cfg.validate().expect("a valid random config");
    cfg
}

fn entry_delay(cfg: &AlarmConfig, mode: Mode) -> u32 {
    cfg.modes.get(&mode).map_or(0, |m| m.entry_delay_secs)
}

fn run(seed: u64) {
    let mut rng = Rng(seed | 1);
    let cfg = random_config(&mut rng);
    let mut view = MapView::default();
    for i in 0..DOORS {
        view.readings.insert(door(i), reading(&mut rng));
    }
    let mut now: Timestamp = t0();
    let mut m = Machine::new(now);
    let doors: Vec<EntityId> = (0..DOORS).map(door).collect();
    let tampers: Vec<EntityId> = (0..DOORS).map(tamper).collect();

    for step in 0..STEPS {
        now += SignedDuration::from_secs(rng.below(121) as i64);
        let before = m.clone();
        let kind = rng.below(10);
        // Keep the world in step with the input, as the plugin does.
        let d = rng.below(DOORS as u64) as usize;
        let from = view.readings[&doors[d]];
        let mut to = reading(&mut rng);
        if to == from {
            to = if from == Reading::Open {
                Reading::Closed
            } else {
                Reading::Open
            };
        }
        let on = rng.chance(2);
        let mode = match rng.below(3) {
            0 => Mode::Home,
            1 => Mode::Away,
            _ => Mode::Night,
        };
        let force = rng.chance(3);
        if kind == 6
            && rng.chance(2)
            && let Some(until) = m.until
            && until > now
        {
            now = until;
        }
        let input = match kind {
            0 | 1 => Input::Arm {
                mode,
                force,
                by: "prop",
            },
            2 => Input::Disarm { by: "prop" },
            3 => Input::Panic { by: "prop" },
            4 | 5 => {
                view.readings.insert(doors[d].clone(), to);
                Input::Sensor {
                    entity: &doors[d],
                    from,
                    to,
                }
            }
            6 | 7 => Input::Deadline,
            8 => {
                if on {
                    view.tampers.insert(tampers[d].clone());
                } else {
                    view.tampers.remove(&tampers[d]);
                }
                Input::Tamper {
                    entity: &tampers[d],
                    on,
                }
            }
            _ => {
                if rng.chance(4) {
                    Input::Restored
                } else {
                    Input::Deadline
                }
            }
        };
        let was_disarm = matches!(input, Input::Disarm { .. });
        let was_panic = matches!(input, Input::Panic { .. });
        let out = m.step(&cfg, &view, input.clone(), now);
        let ctx = || format!("seed {seed}: {input:?} at {now}: {before:?} -> {m:?}");

        // 1 and 2: the shape of `until` and `mode`.
        let timed = matches!(m.phase, Phase::Arming | Phase::Pending | Phase::Triggered);
        assert_eq!(m.until.is_some(), timed, "1: {}", ctx());
        if matches!(m.phase, Phase::Arming | Phase::Armed | Phase::Pending) {
            assert!(m.mode.is_some(), "2: {}", ctx());
        }
        // 3: a disarm always disarms.
        if was_disarm {
            assert_eq!(m.phase, Phase::Disarmed, "3: {}", ctx());
            assert!(m.bypassed.is_empty(), "3: {}", ctx());
        }
        // 4 and 5: only the listed things trigger, and a disarmed panel only on a panic.
        if before.phase != Phase::Triggered && m.phase == Phase::Triggered {
            let ok = match &input {
                Input::Deadline | Input::Restored => before.phase == Phase::Pending,
                Input::Tamper { .. } | Input::Panic { .. } => true,
                Input::Sensor { entity, to, .. } => {
                    let instant = cfg
                        .sensors
                        .iter()
                        .any(|s| &s.entity == *entity && s.instant);
                    let delay = before.mode.map_or(0, |mo| entry_delay(&cfg, mo));
                    *to == Reading::Open
                        && ((before.phase == Phase::Armed && (delay == 0 || instant))
                            || (before.phase == Phase::Pending && instant))
                }
                _ => false,
            };
            assert!(ok, "4: {}", ctx());
            if before.phase == Phase::Disarmed {
                assert!(was_panic, "5: {}", ctx());
            }
        }
        // 6: bypassed doors are watched in the mode and not closed.
        for e in &m.bypassed {
            let mo = m.mode.expect("a bypassed door needs a mode");
            assert!(cfg.watches(e, mo), "6: {}", ctx());
            assert_ne!(view.readings[e], Reading::Closed, "6: {}", ctx());
        }
        // 7: the state string matches the phase and the mode.
        let expected = match (m.phase, m.mode) {
            (Phase::Disarmed, _) => "disarmed".to_string(),
            (Phase::Arming, _) => "arming".to_string(),
            (Phase::Pending, _) => "pending".to_string(),
            (Phase::Triggered, _) => "triggered".to_string(),
            (Phase::Armed, Some(mo)) => format!("armed_{}", mo.as_str()),
            (Phase::Armed, None) => "armed_?".to_string(),
        };
        assert_eq!(m.state(), expected, "7: {}", ctx());
        assert!(
            [
                "disarmed",
                "arming",
                "armed_home",
                "armed_away",
                "armed_night",
                "pending",
                "triggered"
            ]
            .contains(&m.state()),
            "7: {}",
            ctx()
        );
        // 8: time never runs backwards in `since`.
        assert!(m.since >= before.since, "8: {}", ctx());
        if matches!(out, Outcome::Unchanged) {
            assert_eq!(m, before, "unchanged: {}", ctx());
        }
        // 9: the attributes always serialise. Building them is slow in a debug build, so this
        // runs on every fifth step and on the last one of each run (about 100,000 checks).
        if step % 5 == 0 || step == STEPS - 1 {
            let attrs = m.attributes(&cfg, &view);
            assert!(serde_json::to_string(&attrs).is_ok(), "9: {}", ctx());
        }
    }
}

#[test]
fn ten_thousand_random_runs_keep_every_invariant() {
    for n in 0..RUNS {
        run(0x9E37_79B9_7F4A_7C15u64.wrapping_mul(n + 1) ^ 0xA1A2_0000_0000_0001);
    }
}

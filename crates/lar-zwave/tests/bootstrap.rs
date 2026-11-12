//! Card BS: the S2 pairing state machines, an `Including` stepped against a `Joining`.
//!
//! Card S2 (real encryption) was not available while this was written. The loop below
//! therefore simulates encryption: a `Send` with `key: Some(k)` is queued together with the
//! actual 16 key bytes the sender would encrypt with, taken from the `DerivedKeys` each side set
//! through `SetTempKeys` (or, for a network key, `network_keys` of the key that side holds). The
//! receiver delivers the frame as `FromNode { key: Some(k') }` only if one of its own keys has the
//! same bytes. A wrong PIN or a wrong key therefore still makes the step fail, as a failed
//! decryption would.

use std::collections::VecDeque;

use lar_zwave::security::bootstrap::{Action, GrantPolicy, Including, Input, Joining, Timer};
use lar_zwave::security::crypto::{DerivedKeys, dsk_text, network_keys};
use lar_zwave::security::s2::KeyRef;
use lar_zwave::security::{Keys, NetworkKey, SecurityClass};

use SecurityClass::{S2AccessControl, S2Authenticated, S2Unauthenticated};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Who {
    Inc,
    Join,
}

impl Who {
    fn other(self) -> Who {
        match self {
            Who::Inc => Who::Join,
            Who::Join => Who::Inc,
        }
    }
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug)]
struct Msg {
    from: Who,
    plain: Vec<u8>,
    key: Option<KeyRef>,
    /// The bytes of the key the sender used (stands in for the ciphertext).
    key_bytes: Option<[u8; 16]>,
}

fn controller_keys() -> Keys {
    Keys {
        s2_unauthenticated: Some(NetworkKey::from_hex("000102030405060708090a0b0c0d0e0f").unwrap()),
        s2_authenticated: Some(NetworkKey::from_hex("101112131415161718191a1b1c1d1e1f").unwrap()),
        s2_access_control: Some(NetworkKey::from_hex("202122232425262728292a2b2c2d2e2f").unwrap()),
    }
}

type Interceptor = Box<dyn FnMut(&mut Msg) -> bool>;

struct Pair {
    inc: Including,
    join: Joining,
    inc_keys: Keys,
    temp: [Option<DerivedKeys>; 2],
    timer: [Option<Timer>; 2],
    queue: VecDeque<Msg>,
    /// Everything that was sent, in order.
    sent: Vec<Msg>,
    /// Frames the receiver could not decrypt.
    undecryptable: Vec<Msg>,
    done: [Option<Vec<SecurityClass>>; 2],
    failed: [Option<String>; 2],
    dsk: Vec<String>,
    /// Inspect or change a message before it is delivered; return false to drop it.
    intercept: Option<Interceptor>,
}

impl Pair {
    fn new(requested: Vec<SecurityClass>, policy: GrantPolicy) -> Pair {
        let keys = controller_keys();
        let join = Joining::new(5, requested);
        let inc = Including::new(1, 5, &keys, policy);
        Pair {
            inc,
            join,
            inc_keys: keys,
            temp: [None, None],
            timer: [None, None],
            queue: VecDeque::new(),
            sent: Vec::new(),
            undecryptable: Vec::new(),
            done: [None, None],
            failed: [None, None],
            dsk: Vec::new(),
            intercept: None,
        }
    }

    /// A pair whose policy has the node's real PIN.
    fn with_pin(requested: Vec<SecurityClass>, allow_ac: bool) -> Pair {
        let mut p = Pair::new(
            requested.clone(),
            GrantPolicy {
                pin: None,
                allow_access_control: allow_ac,
            },
        );
        let pin = p.join.pin();
        p.inc = Including::new(
            1,
            5,
            &p.inc_keys,
            GrantPolicy {
                pin: Some(pin),
                allow_access_control: allow_ac,
            },
        );
        p
    }

    fn key_bytes(&self, who: Who, key: KeyRef) -> Option<[u8; 16]> {
        match key {
            KeyRef::Temp => self.temp[who.index()].as_ref().map(|t| t.ccm),
            KeyRef::Class(c) => {
                let keys = match who {
                    Who::Inc => Some(self.inc_keys.clone()),
                    Who::Join => self.join.granted_keys(),
                };
                keys?.get(c).map(|k| network_keys(k).ccm)
            }
        }
    }

    /// The key a receiver would find for these key bytes, trying the temporary key first.
    fn find_key(&self, who: Who, bytes: [u8; 16]) -> Option<KeyRef> {
        let candidates = [
            KeyRef::Temp,
            KeyRef::Class(S2AccessControl),
            KeyRef::Class(S2Authenticated),
            KeyRef::Class(S2Unauthenticated),
        ];
        candidates
            .into_iter()
            .find(|k| self.key_bytes(who, *k) == Some(bytes))
    }

    fn apply(&mut self, who: Who, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Send { plain, key } => {
                    let key_bytes = key.map(|k| {
                        self.key_bytes(who, k)
                            .unwrap_or_else(|| panic!("{who:?} sent under {k:?} without having it"))
                    });
                    let msg = Msg {
                        from: who,
                        plain,
                        key,
                        key_bytes,
                    };
                    self.sent.push(msg.clone());
                    self.queue.push_back(msg);
                }
                Action::UseKey(_) => {}
                Action::SetTempKeys(d) => self.temp[who.index()] = Some(d),
                Action::StartTimer(t, _) => self.timer[who.index()] = Some(t),
                Action::StopTimer(t) => {
                    if self.timer[who.index()] == Some(t) {
                        self.timer[who.index()] = None;
                    }
                }
                Action::ShowDsk(d) => {
                    assert_eq!(who, Who::Inc, "only the controller shows a DSK");
                    self.dsk.push(d);
                }
                Action::Done { granted } => {
                    assert!(self.done[who.index()].is_none(), "Done twice");
                    self.done[who.index()] = Some(granted);
                }
                Action::Failed(why) => {
                    assert!(self.failed[who.index()].is_none(), "Failed twice");
                    self.failed[who.index()] = Some(why);
                }
            }
        }
    }

    fn step(&mut self, who: Who, input: Input<'_>) {
        let actions = match who {
            Who::Inc => self.inc.step(input),
            Who::Join => self.join.step(input),
        };
        self.apply(who, actions);
    }

    fn start(&mut self) {
        self.step(Who::Join, Input::Start);
        self.step(Who::Inc, Input::Start);
    }

    /// Delivers the next queued message. Returns false if there was none.
    fn pump_one(&mut self) -> bool {
        let Some(mut msg) = self.queue.pop_front() else {
            return false;
        };
        if let Some(f) = self.intercept.as_mut()
            && !f(&mut msg)
        {
            return true;
        }
        let to = msg.from.other();
        let key = match msg.key_bytes {
            None => None,
            Some(bytes) => match self.find_key(to, bytes) {
                Some(k) => Some(k),
                None => {
                    self.undecryptable.push(msg);
                    return true;
                }
            },
        };
        let plain = msg.plain.clone();
        self.step(to, Input::FromNode { plain: &plain, key });
        true
    }

    fn run(&mut self) {
        let mut guard = 0;
        while self.pump_one() {
            guard += 1;
            assert!(guard < 200, "the exchange does not end");
        }
    }

    /// Runs until `who` has `timer` armed (before delivering anything further).
    fn run_until_timer(&mut self, who: Who, timer: Timer) {
        let mut guard = 0;
        while self.timer[who.index()] != Some(timer) {
            assert!(self.pump_one(), "never reached {timer:?}");
            guard += 1;
            assert!(guard < 200);
        }
    }

    fn fire(&mut self, who: Who, timer: Timer) {
        // A timer that fires is no longer running.
        if self.timer[who.index()] == Some(timer) {
            self.timer[who.index()] = None;
        }
        self.step(who, Input::TimerFired(timer));
    }

    fn sent_by(&self, who: Who) -> Vec<&Msg> {
        self.sent.iter().filter(|m| m.from == who).collect()
    }
}

fn is_kex_fail(m: &Msg, code: u8) -> bool {
    m.plain == [0x9F, 0x07, code] && m.key.is_none()
}

fn kex_fail_codes(p: &Pair, who: Who) -> Vec<u8> {
    p.sent_by(who)
        .iter()
        .filter(|m| m.plain.len() == 3 && m.plain[..2] == [0x9F, 0x07])
        .map(|m| m.plain[2])
        .collect()
}

// 1. -----------------------------------------------------------------------------------------

#[test]
fn authenticated_and_unauthenticated_with_the_right_pin() {
    let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
    p.start();
    p.run();

    let want = vec![S2Unauthenticated, S2Authenticated];
    assert_eq!(p.done[Who::Inc.index()], Some(want.clone()));
    assert_eq!(p.done[Who::Join.index()], Some(want));
    assert_eq!(p.failed, [None, None]);
    assert!(p.undecryptable.is_empty());

    let keys = controller_keys();
    let got = p.join.granted_keys().expect("keys after Done");
    assert_eq!(got.s2_unauthenticated, keys.s2_unauthenticated);
    assert_eq!(got.s2_authenticated, keys.s2_authenticated);
    assert_eq!(got.s2_access_control, None);

    // No timer is left running, and no KEX Fail was sent.
    assert_eq!(p.timer, [None, None]);
    assert!(kex_fail_codes(&p, Who::Inc).is_empty());
    assert!(kex_fail_codes(&p, Who::Join).is_empty());
}

#[test]
fn the_message_flow_matches_the_specification() {
    let mut p = Pair::with_pin(vec![S2Authenticated], false);
    p.start();
    p.run();
    let flow: Vec<(Who, u8, Option<KeyRef>)> =
        p.sent.iter().map(|m| (m.from, m.plain[1], m.key)).collect();
    let t = Some(KeyRef::Temp);
    let k = Some(KeyRef::Class(S2Authenticated));
    assert_eq!(
        flow,
        vec![
            (Who::Inc, 0x04, None),  // KEX Get
            (Who::Join, 0x05, None), // KEX Report
            (Who::Inc, 0x06, None),  // KEX Set
            (Who::Join, 0x08, None), // Public Key Report
            (Who::Inc, 0x08, None),  // Public Key Report
            (Who::Join, 0x06, t),    // KEX Set echo
            (Who::Inc, 0x05, t),     // KEX Report echo
            (Who::Join, 0x09, t),    // Network Key Get
            (Who::Inc, 0x0A, t),     // Network Key Report
            (Who::Join, 0x0B, k),    // Network Key Verify, under the new key
            (Who::Inc, 0x0C, t),     // Transfer End (verified)
            (Who::Join, 0x0C, t),    // Transfer End (complete)
        ]
    );
    // The node hid its PIN block; the controller marked its own key as the including node's.
    assert_eq!(p.sent[3].plain[2], 0x00);
    assert_eq!(p.sent[3].plain[3..5], [0, 0]);
    assert_eq!(p.sent[4].plain[2], 0x01);
    // KEX Set: no echo, scheme 1, Curve25519, S2 Authenticated.
    assert_eq!(p.sent[2].plain, [0x9F, 0x06, 0x00, 0x02, 0x01, 0x02]);
    assert_eq!(p.sent[1].plain, [0x9F, 0x05, 0x00, 0x02, 0x01, 0x02]);
    // The echoes only add the echo flag.
    assert_eq!(p.sent[5].plain, [0x9F, 0x06, 0x01, 0x02, 0x01, 0x02]);
    assert_eq!(p.sent[6].plain, [0x9F, 0x05, 0x01, 0x02, 0x01, 0x02]);
    // The Network Key Report carries the class bit and the 16 key bytes.
    assert_eq!(p.sent[8].plain.len(), 2 + 1 + 16);
    assert_eq!(p.sent[8].plain[2], 0x02);
    assert_eq!(p.sent[10].plain, [0x9F, 0x0C, 0x02]);
    assert_eq!(p.sent[11].plain, [0x9F, 0x0C, 0x01]);
}

#[test]
fn all_three_classes_are_requested_highest_first() {
    let mut p = Pair::with_pin(
        vec![S2Unauthenticated, S2Authenticated, S2AccessControl],
        true,
    );
    p.start();
    p.run();
    let want = vec![S2Unauthenticated, S2Authenticated, S2AccessControl];
    assert_eq!(p.done[Who::Inc.index()], Some(want.clone()));
    assert_eq!(p.done[Who::Join.index()], Some(want));
    let gets: Vec<u8> = p
        .sent_by(Who::Join)
        .iter()
        .filter(|m| m.plain[1] == 0x09)
        .map(|m| m.plain[2])
        .collect();
    assert_eq!(gets, [0x04, 0x02, 0x01]);
    assert_eq!(p.join.granted_keys(), Some(controller_keys()));
    // The Transfer End after each Verify, and one more from the node at the end.
    let ends = p.sent.iter().filter(|m| m.plain[1] == 0x0C).count();
    assert_eq!(ends, 4);
}

// 2. -----------------------------------------------------------------------------------------

#[test]
fn a_wrong_pin_fails_on_both_sides() {
    let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
    let wrong = p.join.pin().wrapping_add(1);
    p.inc = Including::new(
        1,
        5,
        &p.inc_keys,
        GrantPolicy {
            pin: Some(wrong),
            allow_access_control: false,
        },
    );
    p.start();
    p.run();
    // The node's echo came under a different temporary key, so it was not delivered.
    assert_eq!(p.undecryptable.len(), 1);
    assert_eq!(p.undecryptable[0].plain[1], 0x06);
    assert_eq!(p.timer[Who::Inc.index()], Some(Timer::Tai2));
    assert_eq!(p.done, [None, None]);

    // Nothing arrives, so the timer ends the pairing; the node is told.
    p.fire(Who::Inc, Timer::Tai2);
    p.run();
    assert!(p.failed[Who::Inc.index()].is_some());
    assert!(p.failed[Who::Join.index()].is_some());
    assert!(p.sent_by(Who::Inc).iter().any(|m| is_kex_fail(m, 0x06)));
    assert_eq!(p.done, [None, None]);
}

#[test]
fn a_verify_under_the_wrong_key_fails() {
    let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
    // The node signs its Verify with the temporary key instead of the new key: stop just
    // before it is delivered and hand it over with the wrong key.
    p.start();
    let mut guard = 0;
    while let Some(front) = p.queue.front() {
        if front.plain.get(1) == Some(&0x0B) {
            break;
        }
        p.pump_one();
        guard += 1;
        assert!(guard < 50);
    }
    let verify = p.queue.pop_front().expect("a Network Key Verify");
    assert_eq!(verify.key, Some(KeyRef::Class(S2Authenticated)));
    p.step(
        Who::Inc,
        Input::FromNode {
            plain: &verify.plain,
            key: Some(KeyRef::Temp),
        },
    );
    assert!(p.failed[Who::Inc.index()].is_some());
    assert_eq!(kex_fail_codes(&p, Who::Inc), [0x09]);
    assert_eq!(p.done[Who::Inc.index()], None);
}

// 3. -----------------------------------------------------------------------------------------

#[test]
fn without_a_pin_only_unauthenticated_is_granted() {
    let mut p = Pair::new(
        vec![S2Authenticated, S2Unauthenticated],
        GrantPolicy {
            pin: None,
            allow_access_control: false,
        },
    );
    p.start();
    p.run();
    let want = vec![S2Unauthenticated];
    assert_eq!(p.done[Who::Inc.index()], Some(want.clone()));
    assert_eq!(p.done[Who::Join.index()], Some(want));
    let got = p.join.granted_keys().unwrap();
    assert_eq!(got.s2_unauthenticated, controller_keys().s2_unauthenticated);
    assert_eq!(got.s2_authenticated, None);
    // The KEX Set granted only the Unauthenticated bit.
    assert_eq!(p.sent[2].plain, [0x9F, 0x06, 0x00, 0x02, 0x01, 0x01]);
    // With no PIN block hidden, the node showed its whole key.
    assert!(p.sent[3].plain[3..5] != [0, 0] || p.join.pin() == 0);
}

#[test]
fn a_node_that_only_wants_authenticated_fails_without_a_pin() {
    let mut p = Pair::new(
        vec![S2Authenticated],
        GrantPolicy {
            pin: None,
            allow_access_control: false,
        },
    );
    p.start();
    p.run();
    assert!(p.failed[Who::Inc.index()].is_some());
    assert!(p.failed[Who::Join.index()].is_some());
    assert_eq!(kex_fail_codes(&p, Who::Inc), [0x01]);
}

// 4. -----------------------------------------------------------------------------------------

#[test]
fn access_control_is_not_granted_unless_allowed() {
    let mut p = Pair::with_pin(vec![S2AccessControl, S2Unauthenticated], false);
    p.start();
    p.run();
    let want = vec![S2Unauthenticated];
    assert_eq!(p.done[Who::Inc.index()], Some(want.clone()));
    assert_eq!(p.done[Who::Join.index()], Some(want));
    assert_eq!(p.join.granted_keys().unwrap().s2_access_control, None);

    // A node that asks for Access Control only gets a KEX Fail (KEX_KEY).
    let mut p = Pair::with_pin(vec![S2AccessControl], false);
    p.start();
    p.run();
    assert_eq!(kex_fail_codes(&p, Who::Inc), [0x01]);
    assert!(p.failed.iter().all(Option::is_some));

    // And with permission it is granted.
    let mut p = Pair::with_pin(vec![S2AccessControl], true);
    p.start();
    p.run();
    assert_eq!(p.done[Who::Inc.index()], Some(vec![S2AccessControl]));
    assert_eq!(p.done[Who::Join.index()], Some(vec![S2AccessControl]));
}

// 5. -----------------------------------------------------------------------------------------

fn fresh_including() -> Including {
    Including::new(
        1,
        5,
        &controller_keys(),
        GrantPolicy {
            pin: Some(12345),
            allow_access_control: false,
        },
    )
}

fn sends(actions: &[Action]) -> Vec<(&[u8], Option<KeyRef>)> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Send { plain, key } => Some((plain.as_slice(), *key)),
            _ => None,
        })
        .collect()
}

#[test]
fn start_sends_kex_get_and_arms_ta1() {
    let mut inc = fresh_including();
    let out = inc.step(Input::Start);
    assert_eq!(sends(&out), [(&[0x9F, 0x04][..], None)]);
    assert!(out.contains(&Action::StartTimer(
        Timer::Ta1,
        std::time::Duration::from_secs(10)
    )));
}

#[test]
fn a_kex_report_without_curve25519_or_scheme_1_fails_with_the_matching_code() {
    for (report, code) in [
        ([0x9F, 0x05, 0x00, 0x02, 0x00, 0x02], 0x03), // no curve
        ([0x9F, 0x05, 0x00, 0x00, 0x01, 0x02], 0x02), // no scheme 1
        ([0x9F, 0x05, 0x00, 0x04, 0x01, 0x02], 0x02), // only a scheme we do not know
        ([0x9F, 0x05, 0x00, 0x02, 0x01, 0x80], 0x01), // only S0
        ([0x9F, 0x05, 0x00, 0x02, 0x01, 0x00], 0x01), // no key at all
    ] {
        let mut inc = fresh_including();
        inc.step(Input::Start);
        let out = inc.step(Input::FromNode {
            plain: &report,
            key: None,
        });
        assert_eq!(
            sends(&out),
            [(&[0x9F, 0x07, code][..], None)],
            "{report:x?}"
        );
        assert!(matches!(out.last(), Some(Action::Failed(_))));
        assert!(out.contains(&Action::StopTimer(Timer::Ta1)));
        // Nothing more is sent afterwards.
        assert!(inc.step(Input::TimerFired(Timer::Ta1)).is_empty());
        assert!(
            inc.step(Input::FromNode {
                plain: &report,
                key: None
            })
            .is_empty()
        );
    }
}

#[test]
fn a_kex_report_with_the_echo_flag_or_csa_is_refused() {
    for report in [
        [0x9F, 0x05, 0x01, 0x02, 0x01, 0x01], // echo
        [0x9F, 0x05, 0x02, 0x02, 0x01, 0x01], // client-side authentication
    ] {
        let mut inc = fresh_including();
        inc.step(Input::Start);
        let out = inc.step(Input::FromNode {
            plain: &report,
            key: None,
        });
        assert_eq!(sends(&out).len(), 1);
        assert!(matches!(out.last(), Some(Action::Failed(_))));
    }
}

#[test]
fn short_and_odd_frames_never_panic() {
    let mut inc = fresh_including();
    inc.step(Input::Start);
    for f in [
        &[][..],
        &[0x9F][..],
        &[0x9F, 0x05][..],
        &[0x9F, 0x05, 0, 0][..],
        &[0x20, 0x01][..],
    ] {
        let out = inc.step(Input::FromNode {
            plain: f,
            key: None,
        });
        // Either ignored, or a clean failure.
        assert!(out.is_empty() || matches!(out.last(), Some(Action::Failed(_))));
        if !out.is_empty() {
            break;
        }
    }
    let mut join = Joining::new(5, vec![S2Unauthenticated]);
    join.step(Input::Start);
    for f in [
        &[][..],
        &[0x9F][..],
        &[0x9F, 0x06][..],
        &[0x9F, 0x08, 1][..],
    ] {
        let _ = join.step(Input::FromNode {
            plain: f,
            key: None,
        });
    }
}

// 6. -----------------------------------------------------------------------------------------

/// Runs a good pairing until `who` arms `timer`, then fires it.
fn timer_ends_pairing(timer: Timer) {
    let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
    p.start();
    p.run_until_timer(Who::Inc, timer);
    let before = p.sent.len();
    p.fire(Who::Inc, timer);
    // KEX Fail (cancel) was sent, and pairing failed.
    assert_eq!(p.sent.len(), before + 1, "{timer:?}");
    assert!(is_kex_fail(p.sent.last().unwrap(), 0x06), "{timer:?}");
    assert!(p.failed[Who::Inc.index()].is_some(), "{timer:?}");
    assert_eq!(p.timer[Who::Inc.index()], None);

    // No further sends, whatever arrives or fires.
    let left_over: Vec<_> = p.queue.iter().cloned().collect();
    for m in left_over {
        let to = m.from.other();
        if to == Who::Inc {
            let key = m.key;
            p.step(
                Who::Inc,
                Input::FromNode {
                    plain: &m.plain,
                    key,
                },
            );
        }
    }
    p.fire(Who::Inc, timer);
    p.step(Who::Inc, Input::SendFailed);
    // Only the KEX Fail was added by the controller since the timer.
    assert_eq!(kex_fail_codes(&p, Who::Inc), [0x06], "{timer:?}");
    let after: Vec<_> = p.sent[before..]
        .iter()
        .filter(|m| m.from == Who::Inc)
        .collect();
    assert_eq!(after.len(), 1, "{timer:?}");

    // The node receives the KEX Fail and gives up without answering.
    let fail = p.sent.last().unwrap().clone();
    let node_sent = p.sent_by(Who::Join).len();
    p.step(
        Who::Join,
        Input::FromNode {
            plain: &fail.plain,
            key: None,
        },
    );
    assert!(p.failed[Who::Join.index()].is_some());
    assert_eq!(p.sent_by(Who::Join).len(), node_sent);
}

#[test]
fn ta1_ends_pairing() {
    // Nothing answers the KEX Get.
    let mut inc = fresh_including();
    inc.step(Input::Start);
    let out = inc.step(Input::TimerFired(Timer::Ta1));
    assert_eq!(sends(&out), [(&[0x9F, 0x07, 0x06][..], None)]);
    assert!(matches!(out.last(), Some(Action::Failed(_))));
    assert!(inc.step(Input::TimerFired(Timer::Ta1)).is_empty());
}

#[test]
fn ta2_ends_pairing() {
    timer_ends_pairing(Timer::Ta2);
}

#[test]
fn tai2_ends_pairing() {
    timer_ends_pairing(Timer::Tai2);
}

#[test]
fn ta3_ends_pairing() {
    timer_ends_pairing(Timer::Ta3);
}

#[test]
fn ta4_ends_pairing() {
    timer_ends_pairing(Timer::Ta4);
}

#[test]
fn ta5_ends_pairing() {
    timer_ends_pairing(Timer::Ta5);
}

#[test]
fn ta3_also_ends_pairing_between_two_keys() {
    let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
    p.start();
    // Ta3 is armed twice: after the KEX Report echo and after the first Transfer End.
    p.run_until_timer(Who::Inc, Timer::Ta3);
    p.run_until_timer(Who::Inc, Timer::Ta4);
    p.run_until_timer(Who::Inc, Timer::Ta3);
    p.fire(Who::Inc, Timer::Ta3);
    assert!(p.failed[Who::Inc.index()].is_some());
    assert!(is_kex_fail(p.sent.last().unwrap(), 0x06));
}

#[test]
fn a_timer_that_is_not_running_is_ignored() {
    let mut p = Pair::with_pin(vec![S2Unauthenticated], false);
    p.start();
    p.run_until_timer(Who::Inc, Timer::Ta2);
    let before = p.sent.len();
    p.fire(Who::Inc, Timer::Ta1); // already stopped
    p.fire(Who::Inc, Timer::Ta5); // never started
    assert_eq!(p.sent.len(), before);
    assert_eq!(p.failed[Who::Inc.index()], None);
    p.run();
    assert!(p.done[Who::Inc.index()].is_some());
}

#[test]
fn the_nodes_timers_end_pairing_too() {
    // Tai1 waits for the KEX Get, and later for the KEX Set; Tai2 for each later step.
    let mut j = Joining::new(5, vec![S2Unauthenticated]);
    let out = j.step(Input::Start);
    assert!(out.contains(&Action::StartTimer(
        Timer::Tai1,
        std::time::Duration::from_secs(30)
    )));
    let out = j.step(Input::TimerFired(Timer::Tai1));
    assert_eq!(sends(&out), [(&[0x9F, 0x07, 0x06][..], None)]);
    assert!(matches!(out.last(), Some(Action::Failed(_))));
    assert!(j.step(Input::TimerFired(Timer::Tai1)).is_empty());

    for (stop_at, timer) in [
        (1usize, Timer::Tai1),
        (3, Timer::Tai2),
        (5, Timer::Tai2),
        (7, Timer::Tai2),
        (9, Timer::Tai2),
    ] {
        let mut p = Pair::with_pin(vec![S2Authenticated], false);
        p.start();
        // Deliver `stop_at` messages, then fire the node's timer.
        for _ in 0..stop_at {
            assert!(p.pump_one());
        }
        assert_eq!(p.timer[Who::Join.index()], Some(timer), "after {stop_at}");
        p.fire(Who::Join, timer);
        assert!(p.failed[Who::Join.index()].is_some(), "after {stop_at}");
        assert!(is_kex_fail(p.sent.last().unwrap(), 0x06));
        // The controller gets the KEX Fail and stops without answering.
        let sent_by_inc = p.sent_by(Who::Inc).len();
        let msg = p.sent.last().unwrap().clone();
        p.step(
            Who::Inc,
            Input::FromNode {
                plain: &msg.plain,
                key: None,
            },
        );
        assert!(p.failed[Who::Inc.index()].is_some());
        assert_eq!(p.sent_by(Who::Inc).len(), sent_by_inc);
    }
}

#[test]
fn a_send_failure_ends_pairing() {
    let mut p = Pair::with_pin(vec![S2Unauthenticated], false);
    p.start();
    p.pump_one();
    p.step(Who::Inc, Input::SendFailed);
    assert!(p.failed[Who::Inc.index()].is_some());
    assert!(is_kex_fail(p.sent.last().unwrap(), 0x06));
}

// 7. -----------------------------------------------------------------------------------------

#[test]
fn a_changed_kex_set_echo_fails() {
    for change in [
        |m: &mut Msg| m.plain[5] ^= 0x01,  // a different granted key
        |m: &mut Msg| m.plain[2] &= !0x01, // the echo flag missing
        |m: &mut Msg| m.plain[3] = 0x04,   // a different scheme
    ] {
        let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
        p.intercept = Some(Box::new(move |m| {
            if m.from == Who::Join && m.plain[1] == 0x06 {
                change(m);
            }
            true
        }));
        p.start();
        p.run();
        assert!(p.failed[Who::Inc.index()].is_some());
        assert!(p.failed[Who::Join.index()].is_some());
        assert_eq!(kex_fail_codes(&p, Who::Inc), [0x07]);
        assert_eq!(p.done, [None, None]);
    }
}

#[test]
fn a_kex_set_echo_without_encryption_fails() {
    let mut p = Pair::with_pin(vec![S2Unauthenticated], false);
    p.start();
    while !(p
        .queue
        .front()
        .is_some_and(|m| m.from == Who::Join && m.plain[1] == 0x06))
    {
        assert!(p.pump_one());
    }
    let echo = p.queue.pop_front().expect("the KEX Set echo");
    assert_eq!(echo.plain[1], 0x06);
    p.step(
        Who::Inc,
        Input::FromNode {
            plain: &echo.plain,
            key: None,
        },
    );
    assert_eq!(kex_fail_codes(&p, Who::Inc), [0x07]);
}

#[test]
fn a_changed_kex_report_echo_fails_the_node() {
    let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
    p.intercept = Some(Box::new(|m| {
        if m.from == Who::Inc && m.plain[1] == 0x05 && m.plain[2] & 1 == 1 {
            m.plain[5] ^= 0x01;
        }
        true
    }));
    p.start();
    p.run();
    assert!(p.failed[Who::Join.index()].is_some());
    assert_eq!(kex_fail_codes(&p, Who::Join), [0x0A]);
    assert!(p.failed[Who::Inc.index()].is_some());
}

#[test]
fn a_key_that_was_not_granted_is_refused() {
    let mut p = Pair::with_pin(vec![S2Unauthenticated], false);
    p.intercept = Some(Box::new(|m| {
        if m.from == Who::Join && m.plain[1] == 0x09 {
            m.plain[2] = 0x04; // asks for Access Control instead
        }
        true
    }));
    p.start();
    p.run();
    assert_eq!(kex_fail_codes(&p, Who::Inc), [0x08]);
    assert!(p.failed.iter().all(Option::is_some));
    // No key bytes left the controller.
    assert!(p.sent_by(Who::Inc).iter().all(|m| m.plain[1] != 0x0A));
}

#[test]
fn a_node_that_cancels_ends_pairing_quietly() {
    let mut inc = fresh_including();
    inc.step(Input::Start);
    let out = inc.step(Input::FromNode {
        plain: &[0x9F, 0x07, 0x06],
        key: None,
    });
    assert!(sends(&out).is_empty());
    assert!(matches!(out.last(), Some(Action::Failed(_))));
    assert!(out.contains(&Action::StopTimer(Timer::Ta1)));
}

#[test]
fn a_transfer_end_that_is_not_complete_fails() {
    let mut p = Pair::with_pin(vec![S2Unauthenticated], false);
    p.intercept = Some(Box::new(|m| {
        if m.from == Who::Join && m.plain[1] == 0x0C {
            m.plain[2] = 0x00;
        }
        true
    }));
    p.start();
    p.run();
    assert_eq!(kex_fail_codes(&p, Who::Inc), [0x09]);
    assert_eq!(p.done[Who::Inc.index()], None);
}

// 8. -----------------------------------------------------------------------------------------

#[test]
fn show_dsk_carries_the_digits_after_the_pin_block() {
    let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
    p.start();
    p.run();
    assert_eq!(p.dsk.len(), 1);

    // The node's Public Key Report, with its PIN block put back in.
    let report = p
        .sent
        .iter()
        .find(|m| m.from == Who::Join && m.plain[1] == 0x08)
        .expect("the node's Public Key Report");
    let mut public: [u8; 32] = report.plain[3..35].try_into().unwrap();
    assert_eq!(public[..2], [0, 0], "the PIN block is hidden on the wire");
    public[..2].copy_from_slice(&p.join.pin().to_be_bytes());
    let text = dsk_text(&public);
    let (pin_block, rest) = text.split_once('-').unwrap();
    assert_eq!(pin_block, format!("{:05}", p.join.pin()));
    assert_eq!(p.dsk[0], rest);
    assert_eq!(p.dsk[0].split('-').count(), 7);
    assert!(p.dsk[0].split('-').all(|g| g.len() == 5));
}

// 9. -----------------------------------------------------------------------------------------

#[test]
fn debug_output_hides_the_pin_and_the_bytes() {
    let policy = GrantPolicy {
        pin: Some(54321),
        allow_access_control: true,
    };
    let text = format!("{policy:?}");
    assert!(!text.contains("54321"), "{text}");
    assert!(text.contains("redacted"));

    // `Action::Send` shows a length, not a key.
    let mut bytes = vec![0x9F, 0x0A, 0x02];
    bytes.extend_from_slice(&[0xAB; 16]);
    let a = Action::Send {
        plain: bytes.clone(),
        key: Some(KeyRef::Temp),
    };
    let text = format!("{a:?}");
    assert!(!text.to_lowercase().contains("ab, ab"), "{text}");
    assert!(!text.contains("171"), "{text}");
    let i = Input::FromNode {
        plain: &bytes,
        key: None,
    };
    assert!(!format!("{i:?}").contains("171"));

    // A whole pairing leaves no key in any action's Debug output, and no PIN in the failure text.
    let mut p = Pair::with_pin(vec![S2Authenticated, S2Unauthenticated], false);
    let pin = p.join.pin();
    p.start();
    p.run();
    let keys = controller_keys();
    for m in &p.sent {
        let shown = format!(
            "{:?}",
            Action::Send {
                plain: m.plain.clone(),
                key: m.key
            }
        );
        let key_hex = keys.s2_authenticated.as_ref().unwrap().to_hex();
        assert!(!shown.contains(&key_hex));
    }
    let mut p = Pair::with_pin(vec![S2Authenticated], false);
    p.start();
    p.run_until_timer(Who::Inc, Timer::Tai2);
    p.fire(Who::Inc, Timer::Tai2);
    let why = p.failed[Who::Inc.index()].clone().unwrap();
    assert!(!why.contains(&format!("{:05}", p.join.pin())), "{why}");
    let _ = pin;
}

#[test]
fn a_node_answers_a_kex_get_without_start() {
    // The PIN is the first two bytes of the node's key as one number.
    let j = Joining::new(9, vec![S2Authenticated]);
    assert!(j.granted_keys().is_none());
    let mut j2 = Joining::new(9, vec![S2Authenticated]);
    let out = j2.step(Input::FromNode {
        plain: &[0x9F, 0x04],
        key: None,
    });
    assert_eq!(
        sends(&out),
        [(&[0x9F, 0x05, 0x00, 0x02, 0x01, 0x02][..], None)]
    );
}

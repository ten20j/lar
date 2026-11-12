//! Tests of D68's table (card PL).

use lar_zwave::cc::{Report, notification};

use crate::mapping::{Mapped, Update, map_report};
use crate::{Kind, Role};

fn note(kind: u8, event: u8, params: &[u8]) -> Report {
    Report::Notification {
        kind,
        event,
        params: params.to_vec(),
    }
}

fn one(role: Role, state: &str) -> Mapped {
    Mapped::Updates(vec![Update {
        role,
        state: state.into(),
        low_battery: false,
    }])
}

#[test]
fn access_control_moves_the_door() {
    let r = |e| map_report(Kind::Contact, &note(notification::ACCESS_CONTROL, e, &[]));
    assert_eq!(r(0x16), one(Role::Door, "on"));
    assert_eq!(r(0x17), one(Role::Door, "off"));
    assert_eq!(r(0x01), Mapped::Nothing);
}

#[test]
fn tamper_needs_parameter_three_to_clear() {
    let r = |e, p: &[u8]| map_report(Kind::Contact, &note(notification::HOME_SECURITY, e, p));
    assert_eq!(r(0x03, &[]), one(Role::Tamper, "on"));
    assert_eq!(r(0x00, &[0x03]), one(Role::Tamper, "off"));
    assert_eq!(r(0x00, &[0x04]), Mapped::Nothing);
    assert_eq!(r(0x00, &[]), Mapped::Nothing);
}

#[test]
fn water_and_freeze() {
    let w = |e| map_report(Kind::Leak, &note(notification::WATER, e, &[]));
    assert_eq!(w(0x01), one(Role::Leak, "on"));
    assert_eq!(w(0x02), one(Role::Leak, "on"));
    assert_eq!(w(0x00), one(Role::Leak, "off"));
    let h = |e, p: &[u8]| map_report(Kind::Leak, &note(notification::HEAT, e, p));
    assert_eq!(h(0x05, &[]), one(Role::Freeze, "on"));
    assert_eq!(h(0x06, &[]), one(Role::Freeze, "on"));
    assert_eq!(h(0x00, &[]), one(Role::Freeze, "off"));
    assert_eq!(h(0x00, &[0x06]), one(Role::Freeze, "off"));
    assert_eq!(h(0x00, &[0x01]), Mapped::Nothing, "an overheat cleared");
    // Rapid temperature fall is not in D68.
    assert_eq!(h(0x0C, &[]), Mapped::Nothing);
    assert_eq!(h(0x0D, &[]), Mapped::Nothing);
}

#[test]
fn battery_levels() {
    let b = |level, low| map_report(Kind::Contact, &Report::Battery { level, low });
    assert_eq!(
        b(87, false),
        Mapped::Updates(vec![Update {
            role: Role::Battery,
            state: "87".into(),
            low_battery: false
        }])
    );
    assert_eq!(
        b(0, true),
        Mapped::Updates(vec![Update {
            role: Role::Battery,
            state: "0".into(),
            low_battery: true
        }])
    );
}

#[test]
fn fallbacks_act_on_the_main_entity() {
    let bs = Report::BinarySensor { value: true };
    assert_eq!(map_report(Kind::Contact, &bs), one(Role::Door, "on"));
    assert_eq!(map_report(Kind::Leak, &bs), one(Role::Leak, "on"));
    let basic = |v| map_report(Kind::Contact, &Report::Basic { value: v });
    assert_eq!(basic(0xFF), one(Role::Door, "on"));
    assert_eq!(basic(0), one(Role::Door, "off"));
}

#[test]
fn reset_and_the_rest() {
    assert_eq!(
        map_report(Kind::Contact, &Report::DeviceResetLocally),
        Mapped::Reset
    );
    assert_eq!(
        map_report(Kind::Contact, &Report::WakeUpNotification),
        Mapped::Nothing
    );
}

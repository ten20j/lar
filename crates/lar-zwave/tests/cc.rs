//! Tests for the command class parsers and builders (card CC).

use lar_zwave::cc::{self, CcError, Report, SupervisionGet};

fn notif(kind: u8, event: u8, params: &[u8], seq: bool) -> Vec<u8> {
    let mut v = vec![0x71, 0x05, 0x00, 0x00, 0x00, 0xFF, kind, event];
    let mut flags = params.len() as u8;
    if seq {
        flags |= 0x80;
    }
    v.push(flags);
    v.extend_from_slice(params);
    if seq {
        v.push(0x2A);
    }
    v
}

fn expect_notif(cmd: &[u8], kind: u8, event: u8, params: &[u8]) {
    assert_eq!(
        cc::parse(cmd),
        Ok(Some(Report::Notification {
            kind,
            event,
            params: params.to_vec()
        }))
    );
}

#[test]
fn notification_door_open_and_closed() {
    expect_notif(&notif(0x06, 0x16, &[], false), 0x06, 0x16, &[]);
    expect_notif(&notif(0x06, 0x17, &[], false), 0x06, 0x17, &[]);
    // With the sequence number flag, and with an event parameter (open in tilt position).
    expect_notif(&notif(0x06, 0x16, &[], true), 0x06, 0x16, &[]);
    expect_notif(&notif(0x06, 0x16, &[0x01], true), 0x06, 0x16, &[0x01]);
}

#[test]
fn notification_tamper_and_idle() {
    expect_notif(&notif(0x07, 0x03, &[], false), 0x07, 0x03, &[]);
    expect_notif(&notif(0x07, 0x00, &[0x03], false), 0x07, 0x00, &[0x03]);
    expect_notif(&notif(0x07, 0x00, &[0x03], true), 0x07, 0x00, &[0x03]);
}

#[test]
fn notification_leak_and_underheat() {
    expect_notif(&notif(0x05, 0x02, &[], true), 0x05, 0x02, &[]);
    expect_notif(
        &notif(0x05, 0x01, &[0xAA, 0xBB], false),
        0x05,
        0x01,
        &[0xAA, 0xBB],
    );
    expect_notif(&notif(0x05, 0x00, &[0x02], false), 0x05, 0x00, &[0x02]);
    expect_notif(&notif(0x04, 0x06, &[], false), 0x04, 0x06, &[]);
    expect_notif(&notif(0x04, 0x05, &[0x01], true), 0x04, 0x05, &[0x01]);
}

#[test]
fn notification_without_flags_byte_has_no_params() {
    let cmd = [0x71, 0x05, 0, 0, 0, 0xFF, 0x06, 0x16];
    expect_notif(&cmd, 0x06, 0x16, &[]);
}

#[test]
fn notification_v1_alarm_is_not_used() {
    // v1 alarm report: type and level only.
    assert_eq!(cc::parse(&[0x71, 0x05, 0x01, 0xFF]), Ok(None));
    // Notification type 0 in a long report is also a v1 alarm.
    assert_eq!(
        cc::parse(&[0x71, 0x05, 0x01, 0xFF, 0, 0xFF, 0x00, 0x00, 0x00]),
        Ok(None)
    );
    // Other Notification commands (Get, Supported Get).
    assert_eq!(cc::parse(&[0x71, 0x04, 0, 0, 0, 0, 0x06, 0]), Ok(None));
}

#[test]
fn notification_truncated_is_short() {
    assert!(matches!(
        cc::parse(&[0x71, 0x05, 0x01]),
        Err(CcError::Short(_))
    ));
    // Flags say 2 parameter bytes but only 1 follows.
    let cmd = [0x71, 0x05, 0, 0, 0, 0xFF, 0x06, 0x16, 0x02, 0x01];
    assert!(matches!(cc::parse(&cmd), Err(CcError::Short(_))));
    // Sequence number flagged but missing.
    let cmd = [0x71, 0x05, 0, 0, 0, 0xFF, 0x06, 0x16, 0x80];
    assert!(matches!(cc::parse(&cmd), Err(CcError::Short(_))));
}

#[test]
fn battery_reports() {
    assert_eq!(
        cc::parse(&[0x80, 0x03, 0x64]),
        Ok(Some(Report::Battery {
            level: 100,
            low: false
        }))
    );
    assert_eq!(
        cc::parse(&[0x80, 0x03, 0x00]),
        Ok(Some(Report::Battery {
            level: 0,
            low: false
        }))
    );
    assert_eq!(
        cc::parse(&[0x80, 0x03, 0xFF]),
        Ok(Some(Report::Battery {
            level: 0,
            low: true
        }))
    );
    assert!(matches!(
        cc::parse(&[0x80, 0x03, 0x65]),
        Err(CcError::Bad(_))
    ));
    assert!(matches!(cc::parse(&[0x80, 0x03]), Err(CcError::Short(_))));
    assert_eq!(cc::parse(&[0x80, 0x02]), Ok(None));
    assert_eq!(cc::battery_get(), vec![0x80, 0x02]);
}

#[test]
fn wake_up() {
    assert_eq!(
        cc::parse(&[0x84, 0x07]),
        Ok(Some(Report::WakeUpNotification))
    );
    // 43,200 s = 0x00A8C0, node 1.
    assert_eq!(
        cc::parse(&[0x84, 0x06, 0x00, 0xA8, 0xC0, 0x01]),
        Ok(Some(Report::WakeUpInterval {
            seconds: 43_200,
            node: 1
        }))
    );
    assert!(matches!(
        cc::parse(&[0x84, 0x06, 0x00, 0xA8]),
        Err(CcError::Short(_))
    ));
    assert_eq!(
        cc::wake_up_interval_set(43_200, 1),
        vec![0x84, 0x04, 0x00, 0xA8, 0xC0, 0x01]
    );
    assert_eq!(cc::wake_up_interval_get(), vec![0x84, 0x05]);
    assert_eq!(cc::wake_up_no_more_information(), vec![0x84, 0x08]);
}

#[test]
fn association() {
    assert_eq!(cc::association_set(1, &[1]), vec![0x85, 0x01, 0x01, 0x01]);
    assert_eq!(
        cc::association_set(2, &[1, 5]),
        vec![0x85, 0x01, 0x02, 0x01, 0x05]
    );
    assert_eq!(cc::association_get(1), vec![0x85, 0x02, 0x01]);
    let want = Ok(Some(Report::Association {
        group: 1,
        nodes: vec![1, 7],
    }));
    assert_eq!(cc::parse(&[0x85, 0x03, 0x01, 0x05, 0x00, 0x01, 0x07]), want);
    assert_eq!(
        cc::parse(&[0x85, 0x03, 0x01, 0x05, 0x00]),
        Ok(Some(Report::Association {
            group: 1,
            nodes: vec![]
        }))
    );
}

#[test]
fn multi_channel_association() {
    assert_eq!(
        cc::multi_channel_association_set(1, &[1]),
        vec![0x8E, 0x01, 0x01, 0x01]
    );
    assert_eq!(cc::multi_channel_association_get(1), vec![0x8E, 0x02, 0x01]);
    let want = Ok(Some(Report::Association {
        group: 1,
        nodes: vec![1, 7],
    }));
    assert_eq!(cc::parse(&[0x8E, 0x03, 0x01, 0x05, 0x00, 0x01, 0x07]), want);
    // Endpoint destinations after the 0x00 marker are not node ids.
    assert_eq!(
        cc::parse(&[0x8E, 0x03, 0x01, 0x05, 0x00, 0x01, 0x00, 0x09, 0x02]),
        Ok(Some(Report::Association {
            group: 1,
            nodes: vec![1]
        }))
    );
}

#[test]
fn supervision() {
    // Session 0x15 from the low 6 bits (bits 7 and 6 are flags), status updates bit set.
    let cmd = [0x6C, 0x01, 0x80 | 0x15, 0x03, 0x80, 0x03, 0x55];
    assert_eq!(
        cc::parse_supervision_get(&cmd),
        Ok(Some(SupervisionGet {
            session_id: 0x15,
            status_updates: true,
            inner: vec![0x80, 0x03, 0x55]
        }))
    );
    let cmd = [0x6C, 0x01, 0x05, 0x01, 0xAA, 0xEE];
    let got = cc::parse_supervision_get(&cmd).unwrap().unwrap();
    assert!(!got.status_updates);
    assert_eq!(got.inner, vec![0xAA]);
    // Length longer than the data.
    assert!(matches!(
        cc::parse_supervision_get(&[0x6C, 0x01, 0x05, 0x04, 0xAA]),
        Err(CcError::Short(_))
    ));
    assert!(matches!(
        cc::parse_supervision_get(&[0x6C, 0x01, 0x05]),
        Err(CcError::Short(_))
    ));
    assert!(matches!(
        cc::parse_supervision_get(&[0x6C]),
        Err(CcError::Short(_))
    ));
    // A Supervision Report is some other command.
    assert_eq!(
        cc::parse_supervision_get(&[0x6C, 0x02, 0x05, 0xFF, 0x00]),
        Ok(None)
    );
    assert_eq!(
        cc::supervision_report_success(5),
        vec![0x6C, 0x02, 0x05, 0xFF, 0x00]
    );
}

#[test]
fn binary_sensor_basic_and_reset() {
    assert_eq!(
        cc::parse(&[0x30, 0x03, 0xFF]),
        Ok(Some(Report::BinarySensor { value: true }))
    );
    assert_eq!(
        cc::parse(&[0x30, 0x03, 0x00]),
        Ok(Some(Report::BinarySensor { value: false }))
    );
    // v2 adds a sensor type.
    assert_eq!(
        cc::parse(&[0x30, 0x03, 0xFF, 0x0A]),
        Ok(Some(Report::BinarySensor { value: true }))
    );
    assert!(matches!(
        cc::parse(&[0x30, 0x03, 0x42]),
        Err(CcError::Bad(_))
    ));
    assert_eq!(
        cc::parse(&[0x20, 0x01, 0xFF]),
        Ok(Some(Report::Basic { value: 0xFF }))
    );
    assert_eq!(
        cc::parse(&[0x20, 0x03, 0x00, 0x00, 0x00, 0x00]),
        Ok(Some(Report::Basic { value: 0 }))
    );
    assert_eq!(cc::parse(&[0x20, 0x02]), Ok(None));
    assert_eq!(
        cc::parse(&[0x5A, 0x01]),
        Ok(Some(Report::DeviceResetLocally))
    );
}

#[test]
fn unknown_class_and_short_input() {
    assert_eq!(cc::parse(&[0x25, 0x03, 0xFF]), Ok(None));
    assert_eq!(cc::parse(&[0x9F, 0x03]), Ok(None));
    for class in [0x20, 0x30, 0x5A, 0x71, 0x80, 0x84, 0x85, 0x8E] {
        assert!(
            matches!(cc::parse(&[class]), Err(CcError::Short(_))),
            "class {class:#04x}"
        );
    }
    assert!(matches!(cc::parse(&[]), Err(CcError::Short(_))));
}

#[test]
fn never_panics_on_truncation() {
    // Every prefix of a few valid commands must give Ok or Err, never a panic.
    let samples: [&[u8]; 6] = [
        &[0x71, 0x05, 0, 0, 0, 0xFF, 0x07, 0x00, 0x81, 0x03, 0x2A],
        &[0x84, 0x06, 0x00, 0xA8, 0xC0, 0x01],
        &[0x85, 0x03, 0x01, 0x05, 0x00, 0x01],
        &[0x8E, 0x03, 0x01, 0x05, 0x00, 0x01, 0x00, 0x02, 0x01],
        &[0x6C, 0x01, 0x85, 0x02, 0x80, 0x03],
        &[0x80, 0x03, 0x50],
    ];
    for s in samples {
        for n in 0..=s.len() {
            let _ = cc::parse(&s[..n]);
            let _ = cc::parse_supervision_get(&s[..n]);
        }
    }
}

#[test]
fn event_names() {
    assert_eq!(cc::event_name(0x06, 0x16), Some("door_open"));
    assert_eq!(cc::event_name(0x06, 0x17), Some("door_closed"));
    assert_eq!(cc::event_name(0x07, 0x03), Some("tamper"));
    assert_eq!(cc::event_name(0x07, 0x00), Some("idle"));
    assert_eq!(cc::event_name(0x05, 0x01), Some("leak"));
    assert_eq!(cc::event_name(0x05, 0x02), Some("leak"));
    assert_eq!(cc::event_name(0x05, 0x00), Some("idle"));
    assert_eq!(cc::event_name(0x04, 0x05), Some("underheat"));
    assert_eq!(cc::event_name(0x04, 0x06), Some("underheat"));
    assert_eq!(cc::event_name(0x04, 0x02), Some("overheat"));
    assert_eq!(cc::event_name(0x08, 0x0A), Some("battery_replace_soon"));
    assert_eq!(cc::event_name(0x06, 0x99), None);
}

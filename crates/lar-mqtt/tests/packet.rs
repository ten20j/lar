//! Codec tests: exact bytes from the spec, round trips, splitting and errors.

use lar_mqtt::packet::{Connect, Decoder, Packet, Publish, topic_matches};
use lar_mqtt::{ConnectReturnCode, MqttError, Protocol, QoS};

fn enc(p: &Packet) -> Vec<u8> {
    let mut v = Vec::new();
    p.encode(&mut v).unwrap();
    v
}

fn dec(bytes: &[u8]) -> Result<Vec<Packet>, MqttError> {
    Decoder::new(1 << 20).feed(bytes)
}

/// Encodes to exactly `bytes` and decodes back to an equal packet.
fn exact(p: Packet, bytes: &[u8]) {
    assert_eq!(enc(&p), bytes, "encoding of {p:?}");
    assert_eq!(dec(bytes).unwrap(), vec![p]);
}

fn connect(protocol: Protocol) -> Packet {
    Packet::Connect(Connect {
        protocol,
        client_id: "c".into(),
        clean_session: true,
        keep_alive_secs: 60,
        username: Some("u".into()),
        password: Some(b"p".to_vec()),
    })
}

fn publish(len: usize) -> Packet {
    Packet::Publish(Publish {
        dup: false,
        qos: QoS::AtLeastOnce,
        retain: true,
        topic: "a/b".into(),
        pkid: Some(7),
        payload: vec![0xAB; len],
    })
}

#[test]
fn remaining_length_vectors() {
    let cases: [(usize, &[u8]); 8] = [
        (0, &[0x00]),
        (127, &[0x7F]),
        (128, &[0x80, 0x01]),
        (16383, &[0xFF, 0x7F]),
        (16384, &[0x80, 0x80, 0x01]),
        (2097151, &[0xFF, 0xFF, 0x7F]),
        (2097152, &[0x80, 0x80, 0x80, 0x01]),
        (268435455, &[0xFF, 0xFF, 0xFF, 0x7F]),
    ];
    for (len, prefix) in cases {
        // A packet of type PUBLISH whose body is `len` bytes: topic "" (2 bytes) plus payload.
        // Only the small ones are built in full; the big ones check the decoder's header parse.
        if len <= 2097152 {
            let p = Packet::Publish(Publish {
                dup: false,
                qos: QoS::AtMostOnce,
                retain: false,
                topic: String::new(),
                pkid: None,
                payload: vec![0; len.saturating_sub(2)],
            });
            if len >= 2 {
                let bytes = enc(&p);
                assert_eq!(&bytes[1..1 + prefix.len()], prefix, "len {len}");
            }
        }
        // Decoder: header alone, with a limit smaller than the packet, names the size.
        let mut d = Decoder::new(10);
        let mut bytes = vec![0x30];
        bytes.extend_from_slice(prefix);
        let r = d.feed(&bytes);
        if len + 1 + prefix.len() > 10 {
            assert!(matches!(r, Err(MqttError::Protocol(_))), "len {len}");
        }
    }
    // The two ends of the one-byte form through the encoder: PINGREQ is 0, a 127-byte body is 7F.
    assert_eq!(enc(&Packet::PingReq), [0xC0, 0x00]);
    let p = Packet::Publish(Publish {
        dup: false,
        qos: QoS::AtMostOnce,
        retain: false,
        topic: String::new(),
        pkid: None,
        payload: vec![0; 125],
    });
    assert_eq!(&enc(&p)[..2], [0x30, 0x7F]);
}

#[test]
fn exact_bytes() {
    exact(
        connect(Protocol::V31),
        &[
            0x10, 0x15, 0x00, 0x06, 0x4D, 0x51, 0x49, 0x73, 0x64, 0x70, 0x03, 0xC2, 0x00, 0x3C,
            0x00, 0x01, 0x63, 0x00, 0x01, 0x75, 0x00, 0x01, 0x70,
        ],
    );
    exact(
        connect(Protocol::V311),
        &[
            0x10, 0x13, 0x00, 0x04, 0x4D, 0x51, 0x54, 0x54, 0x04, 0xC2, 0x00, 0x3C, 0x00, 0x01,
            0x63, 0x00, 0x01, 0x75, 0x00, 0x01, 0x70,
        ],
    );
    exact(
        Packet::ConnAck {
            session_present: false,
            code: ConnectReturnCode::Accepted,
        },
        &[0x20, 0x02, 0x00, 0x00],
    );
    exact(
        Packet::ConnAck {
            session_present: false,
            code: ConnectReturnCode::BadCredentials,
        },
        &[0x20, 0x02, 0x00, 0x04],
    );
    exact(
        Packet::Publish(Publish {
            dup: false,
            qos: QoS::AtLeastOnce,
            retain: false,
            topic: "a/b".into(),
            pkid: Some(10),
            payload: b"hi".to_vec(),
        }),
        &[
            0x32, 0x09, 0x00, 0x03, 0x61, 0x2F, 0x62, 0x00, 0x0A, 0x68, 0x69,
        ],
    );
    exact(Packet::PubAck { pkid: 10 }, &[0x40, 0x02, 0x00, 0x0A]);
    exact(
        Packet::Subscribe {
            pkid: 1,
            topics: vec![("a/#".into(), QoS::AtMostOnce)],
        },
        &[0x82, 0x08, 0x00, 0x01, 0x00, 0x03, 0x61, 0x2F, 0x23, 0x00],
    );
    exact(
        Packet::SubAck {
            pkid: 1,
            granted: vec![Some(QoS::AtMostOnce)],
        },
        &[0x90, 0x03, 0x00, 0x01, 0x00],
    );
    exact(Packet::PingReq, &[0xC0, 0x00]);
    exact(Packet::PingResp, &[0xD0, 0x00]);
    exact(Packet::Disconnect, &[0xE0, 0x00]);
}

fn all_kinds() -> Vec<Packet> {
    vec![
        connect(Protocol::V31),
        connect(Protocol::V311),
        Packet::Connect(Connect {
            protocol: Protocol::V311,
            client_id: String::new(),
            clean_session: false,
            keep_alive_secs: 0,
            username: None,
            password: None,
        }),
        Packet::ConnAck {
            session_present: true,
            code: ConnectReturnCode::NotAuthorized,
        },
        publish(5),
        Packet::Publish(Publish {
            dup: true,
            qos: QoS::AtMostOnce,
            retain: false,
            topic: "x".into(),
            pkid: None,
            payload: vec![],
        }),
        Packet::PubAck { pkid: 65535 },
        Packet::Subscribe {
            pkid: 3,
            topics: vec![
                ("a".into(), QoS::AtLeastOnce),
                ("b/+".into(), QoS::AtMostOnce),
            ],
        },
        Packet::SubAck {
            pkid: 3,
            granted: vec![Some(QoS::AtLeastOnce), None, Some(QoS::AtMostOnce)],
        },
        Packet::Unsubscribe {
            pkid: 4,
            topics: vec!["a".into(), "b/#".into()],
        },
        Packet::UnsubAck { pkid: 4 },
        Packet::PingReq,
        Packet::PingResp,
        Packet::Disconnect,
    ]
}

#[test]
fn every_kind_round_trips() {
    for p in all_kinds() {
        assert_eq!(dec(&enc(&p)).unwrap(), vec![p]);
    }
}

#[test]
fn big_publish_round_trips() {
    let p = publish(200 * 1024);
    assert_eq!(dec(&enc(&p)).unwrap(), vec![p]);
}

#[test]
fn two_packets_in_one_feed() {
    let mut bytes = enc(&Packet::PingResp);
    bytes.extend(enc(&publish(3)));
    assert_eq!(dec(&bytes).unwrap(), vec![Packet::PingResp, publish(3)]);
}

#[test]
fn byte_at_a_time_and_every_split_point() {
    let packets = vec![connect(Protocol::V31), publish(300), Packet::PingReq];
    let mut stream = Vec::new();
    for p in &packets {
        p.encode(&mut stream).unwrap();
    }
    let mut d = Decoder::new(1 << 20);
    let mut got = Vec::new();
    for b in &stream {
        got.extend(d.feed(&[*b]).unwrap());
    }
    assert_eq!(got, packets);
    for i in 0..=stream.len() {
        for j in i..=stream.len() {
            let mut d = Decoder::new(1 << 20);
            let mut got = Vec::new();
            got.extend(d.feed(&stream[..i]).unwrap());
            got.extend(d.feed(&stream[i..j]).unwrap());
            got.extend(d.feed(&stream[j..]).unwrap());
            assert_eq!(got, packets, "split at {i}, {j}");
        }
    }
}

#[test]
fn decoder_errors() {
    let bad: Vec<(&str, Vec<u8>)> = vec![
        (
            "QoS 2 publish",
            vec![0x34, 0x05, 0x00, 0x01, 0x61, 0x00, 0x01],
        ),
        ("QoS 3 publish", vec![0x36, 0x03, 0x00, 0x01, 0x61]),
        ("PUBREC", vec![0x50, 0x02, 0x00, 0x01]),
        ("PUBREL", vec![0x62, 0x02, 0x00, 0x01]),
        ("PUBCOMP", vec![0x70, 0x02, 0x00, 0x01]),
        ("type 15", vec![0xF0, 0x00]),
        ("type 0", vec![0x00, 0x00]),
        (
            "SUBSCRIBE flags 0",
            vec![0x80, 0x08, 0x00, 0x01, 0x00, 0x03, 0x61, 0x2F, 0x23, 0x00],
        ),
        ("five-byte length", vec![0x30, 0x80, 0x80, 0x80, 0x80, 0x01]),
        ("bad UTF-8 topic", vec![0x30, 0x04, 0x00, 0x02, 0xFF, 0xFE]),
        ("SUBACK code 2", vec![0x90, 0x03, 0x00, 0x01, 0x02]),
        ("SUBACK code 0x81", vec![0x90, 0x03, 0x00, 0x01, 0x81]),
        ("PUBACK too short", vec![0x40, 0x01, 0x00]),
        ("PUBACK too long", vec![0x40, 0x03, 0x00, 0x01, 0x00]),
        ("PINGREQ with body", vec![0xC0, 0x01, 0x00]),
    ];
    for (name, bytes) in bad {
        assert!(
            matches!(dec(&bytes), Err(MqttError::Protocol(_))),
            "{name} should be a protocol error"
        );
    }
    // Reserved CONNECT flag bit.
    let mut c = enc(&connect(Protocol::V31));
    c[11] |= 0x01;
    assert!(matches!(dec(&c), Err(MqttError::Protocol(_))));
    // Unknown protocol level.
    let mut c = enc(&connect(Protocol::V31));
    c[10] = 9;
    assert!(matches!(dec(&c), Err(MqttError::Protocol(_))));
}

#[test]
fn connect_with_will_is_read_and_dropped() {
    let mut body = vec![0x00, 0x06];
    body.extend_from_slice(b"MQIsdp");
    body.extend_from_slice(&[0x03, 0x06, 0x00, 0x3C]); // will + clean session
    body.extend_from_slice(&[0x00, 0x01, b'c']);
    body.extend_from_slice(&[0x00, 0x01, b'w']); // will topic
    body.extend_from_slice(&[0x00, 0x02, b'o', b'k']); // will message
    let mut bytes = vec![0x10, u8::try_from(body.len()).unwrap()];
    bytes.extend(body);
    let got = dec(&bytes).unwrap();
    assert_eq!(
        got,
        vec![Packet::Connect(Connect {
            protocol: Protocol::V31,
            client_id: "c".into(),
            clean_session: true,
            keep_alive_secs: 60,
            username: None,
            password: None,
        })]
    );
}

#[test]
fn connack_session_present_bit() {
    assert_eq!(
        dec(&[0x20, 0x02, 0x01, 0x00]).unwrap(),
        vec![Packet::ConnAck {
            session_present: true,
            code: ConnectReturnCode::Accepted
        }]
    );
}

#[test]
fn oversize_packet_is_an_error_and_the_decoder_stays_failed() {
    let bytes = enc(&publish(1000));
    let mut d = Decoder::new(100);
    assert!(matches!(d.feed(&bytes[..10]), Err(MqttError::Protocol(_))));
    assert!(matches!(
        d.feed(&enc(&Packet::PingReq)),
        Err(MqttError::Protocol(_))
    ));
    // A packet exactly at the limit is fine.
    let ok = enc(&Packet::PingReq);
    assert_eq!(
        Decoder::new(ok.len()).feed(&ok).unwrap(),
        vec![Packet::PingReq]
    );
}

#[test]
fn encoder_errors() {
    let mut out = vec![1, 2, 3];
    let bad_id = Packet::Publish(Publish {
        dup: false,
        qos: QoS::AtMostOnce,
        retain: false,
        topic: "t".into(),
        pkid: Some(1),
        payload: vec![],
    });
    assert!(bad_id.encode(&mut out).is_err());
    let missing_id = Packet::Publish(Publish {
        dup: false,
        qos: QoS::AtLeastOnce,
        retain: false,
        topic: "t".into(),
        pkid: None,
        payload: vec![],
    });
    assert!(missing_id.encode(&mut out).is_err());
    let long_topic = Packet::Publish(Publish {
        dup: false,
        qos: QoS::AtMostOnce,
        retain: false,
        topic: "x".repeat(65536),
        pkid: None,
        payload: vec![],
    });
    assert!(long_topic.encode(&mut out).is_err());
    let empty_sub = Packet::Subscribe {
        pkid: 1,
        topics: vec![],
    };
    assert!(empty_sub.encode(&mut out).is_err());
    assert_eq!(out, [1, 2, 3], "failed encodes leave the buffer alone");
}

#[test]
fn topic_filters() {
    assert!(topic_matches("a/+/c", "a/b/c"));
    assert!(!topic_matches("a/+/c", "a/b/c/d"));
    assert!(!topic_matches("a/+/c", "a/b"));
    assert!(topic_matches("a/#", "a"));
    assert!(topic_matches("a/#", "a/b"));
    assert!(topic_matches("a/#", "a/b/c"));
    assert!(!topic_matches("a/#", "b/c"));
    assert!(topic_matches("#", "x"));
    assert!(topic_matches("#", "x/y/z"));
    assert!(!topic_matches("a/+", "a/b/c"));
    assert!(topic_matches("a/+", "a/b"));
    assert!(topic_matches("a/b", "a/b"));
    assert!(!topic_matches("a/b", "a/c"));
    assert!(!topic_matches("a/b", "a"));
    assert!(topic_matches("+", "a"));
    assert!(!topic_matches("+", "a/b"));
    assert!(!topic_matches("#", "$SYS/x"));
    assert!(topic_matches("$SYS/#", "$SYS/x"));
}

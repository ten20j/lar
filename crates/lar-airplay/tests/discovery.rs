//! Card DS: mDNS discovery. Real answers from two HomePods, malformed input, and a fake responder
//! on 127.0.0.1 (no test ever sends multicast).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use lar_airplay::discovery::{
    DnsError, Record, SpeakerInfo, discover_via, parse_features, parse_message, query, speakers,
};
use lar_hap::{FixedRandom, Random};
use tokio::net::UdpSocket;

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/mdns/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(path).expect("fixture exists")
}

fn from_fixture(name: &str) -> SpeakerInfo {
    let records = parse_message(&fixture(name)).expect("fixture parses");
    let mut found = speakers(&records);
    assert_eq!(found.len(), 1);
    found.remove(0)
}

// A tiny DNS writer for the tests: names are never compressed.
fn put_name(out: &mut Vec<u8>, name: &str) {
    for label in name.split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
}

fn rr(out: &mut Vec<u8>, name: &str, rtype: u16, rdata: &[u8]) {
    put_name(out, name);
    out.extend_from_slice(&rtype.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&10u32.to_be_bytes());
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(rdata);
}

fn message(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0, 0, 0x84, 0, 0, 0];
    out.extend_from_slice(&(records.len() as u16).to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    for r in records {
        out.extend_from_slice(r);
    }
    out
}

fn ptr_rr(instance: &str) -> Vec<u8> {
    let mut r = Vec::new();
    let mut rdata = Vec::new();
    put_name(&mut rdata, &format!("{instance}._airplay._tcp.local"));
    rr(&mut r, "_airplay._tcp.local", 12, &rdata);
    r
}

fn srv_rr(instance: &str, host: &str) -> Vec<u8> {
    let mut r = Vec::new();
    let mut rdata = vec![0, 0, 0, 0, 0x1B, 0x58]; // priority 0, weight 0, port 7000
    put_name(&mut rdata, host);
    rr(
        &mut r,
        &format!("{instance}._airplay._tcp.local"),
        33,
        &rdata,
    );
    r
}

fn txt_rr(instance: &str, entries: &[&str]) -> Vec<u8> {
    let mut r = Vec::new();
    let mut rdata = Vec::new();
    for e in entries {
        rdata.push(e.len() as u8);
        rdata.extend_from_slice(e.as_bytes());
    }
    rr(
        &mut r,
        &format!("{instance}._airplay._tcp.local"),
        16,
        &rdata,
    );
    r
}

fn a_rr(host: &str, ip: [u8; 4]) -> Vec<u8> {
    let mut r = Vec::new();
    rr(&mut r, host, 1, &ip);
    r
}

const TXT: [&str; 6] = [
    "model=AudioAccessory5,1",
    "features=0x4A7FCA00,0x3C356BD0",
    "flags=0x80404",
    "acl=0",
    "osvers=27.2",
    "deviceid=02:8f:d4:29:7e:c3",
];

#[test]
fn the_query_has_the_exact_bytes() {
    let mut expected = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    expected.extend_from_slice(b"\x08_airplay\x04_tcp\x05local\x00");
    expected.extend_from_slice(&[0, 12, 0, 1]);
    assert_eq!(query("_airplay._tcp.local"), expected);
}

#[test]
fn the_kitchen_fixture_matches_the_readme() {
    let s = from_fixture("kitchen.bin");
    assert_eq!(s.name, "Kitchen");
    assert_eq!(s.host, "Kitchen.local");
    assert_eq!(s.port, 7000);
    assert_eq!(s.addrs, vec![IpAddr::V4(Ipv4Addr::new(192, 168, 68, 79))]);
    assert_eq!(s.model, "AudioAccessory5,1");
    assert_eq!(s.features, 0x3C35_6BD0_4A7F_CA00);
    assert_eq!(s.flags, 0x80404);
    assert_eq!(s.acl, Some(0));
    assert_eq!(s.os_version.as_deref(), Some("27.2"));
    assert_eq!(s.source_version.as_deref(), Some("1005.13.2"));
    assert_eq!(s.device_id, "02:8f:d4:29:7E:c3");
    assert!(s.airplay2() && s.transient_pairing() && s.is_homepod());
    assert!(!s.pin_required() && !s.password_required() && !s.home_only());
    assert!(!s.session_active());
    assert_eq!(s.usable(), Ok(()));
}

#[test]
fn the_living_room_fixture_matches_the_readme() {
    let s = from_fixture("living_room.bin");
    assert_eq!(s.name, "Living Room");
    assert_eq!(s.host, "Living-Room.local");
    assert_eq!(s.port, 7000);
    assert_eq!(s.addrs, vec![IpAddr::V4(Ipv4Addr::new(192, 168, 68, 68))]);
    assert_eq!(s.model, "AudioAccessory1,1");
    assert_eq!(s.features, 0x3C35_6BD0_4A7F_CA00);
    assert_eq!(s.flags, 0x80404);
    assert_eq!(s.acl, Some(0));
    assert_eq!(s.device_id, "02:8F:D4:29:7E:C3");
    assert_eq!(s.usable(), Ok(()));
}

#[test]
fn the_fixtures_contain_every_record_kind() {
    let records = parse_message(&fixture("kitchen.bin")).unwrap();
    let count = |f: fn(&Record) -> bool| records.iter().filter(|r| f(r)).count();
    assert_eq!(count(|r| matches!(r, Record::Ptr { .. })), 1);
    assert_eq!(count(|r| matches!(r, Record::Srv { .. })), 1);
    assert_eq!(count(|r| matches!(r, Record::Txt { .. })), 2);
    assert_eq!(count(|r| matches!(r, Record::Aaaa { .. })), 3);
    assert_eq!(count(|r| matches!(r, Record::A { .. })), 1);
}

#[test]
fn parse_features_reads_one_or_two_words() {
    assert_eq!(
        parse_features("0x4A7FCA00,0x3C356BD0"),
        Some(0x3C35_6BD0_4A7F_CA00)
    );
    assert_eq!(parse_features("0x4A7FCA00"), Some(0x4A7F_CA00));
    assert_eq!(parse_features("zz"), None);
    assert_eq!(parse_features(""), None);
    assert_eq!(parse_features("0x"), None);
    assert_eq!(parse_features("0x123456789"), None);
    assert_eq!(parse_features("0x1,"), None);
}

#[test]
fn usable_names_the_first_reason() {
    let ok = from_fixture("kitchen.bin");
    let reason = |f: &dyn Fn(&mut SpeakerInfo)| {
        let mut s = ok.clone();
        f(&mut s);
        s.usable().unwrap_err()
    };
    assert!(reason(&|s| s.flags = 0x8).contains("PIN"));
    assert!(reason(&|s| s.flags = 0x200).contains("PIN"));
    assert!(reason(&|s| s.flags = 0x80).contains("password"));
    assert!(reason(&|s| s.acl = Some(1)).contains("only people who share this home"));
    let no_transient = reason(&|s| s.features &= !((1 << 43) | (1 << 48)));
    assert!(no_transient.contains("doesn't support pairing without a PIN"));
    assert!(reason(&|s| s.features = 0).contains("AirPlay 2"));
    // Bit 48 alone is enough for both.
    let mut only48 = ok.clone();
    only48.features = 1 << 48;
    assert_eq!(only48.usable(), Ok(()));
    // The order: a missing feature is reported before a PIN.
    let mut both = ok.clone();
    both.features = 0;
    both.flags = 0x8;
    assert!(both.usable().unwrap_err().contains("AirPlay 2"));
}

#[test]
fn pw_true_means_a_password() {
    let mut txt = TXT.to_vec();
    txt.push("pw=true");
    let msg = message(&[
        ptr_rr("Den"),
        srv_rr("Den", "Den.local"),
        txt_rr("Den", &txt),
    ]);
    let s = &speakers(&parse_message(&msg).unwrap())[0];
    assert!(s.password_required());
    assert!(s.usable().unwrap_err().contains("password"));
}

#[test]
fn a_txt_entry_without_equals_has_an_empty_value() {
    let msg = message(&[txt_rr("Den", &["flag", "k=v", "e=", "=x"])]);
    let records = parse_message(&msg).unwrap();
    let Record::Txt { entries, .. } = &records[0] else {
        panic!("not a TXT")
    };
    assert_eq!(entries[0], ("flag".to_string(), String::new()));
    assert_eq!(entries[1], ("k".to_string(), "v".to_string()));
    assert_eq!(entries[2], ("e".to_string(), String::new()));
    assert_eq!(entries[3], (String::new(), "x".to_string()));
}

#[test]
fn bad_messages_are_errors() {
    let header = |records: u16| {
        let mut h = vec![0, 0, 0x84, 0, 0, 0];
        h.extend_from_slice(&records.to_be_bytes());
        h.extend_from_slice(&[0, 0, 0, 0]);
        h
    };
    let tail = [0, 1, 0, 1, 0, 0, 0, 10, 0, 0];

    // A pointer to itself.
    let mut m = header(1);
    m.extend_from_slice(&[0xC0, 12]);
    m.extend_from_slice(&tail);
    assert!(matches!(parse_message(&m), Err(DnsError::Malformed(_))));

    // Two names that point at each other's labels: backwards each time, but never ends.
    let mut m = header(1);
    m.extend_from_slice(&[1, b'a', 0xC0, 12]);
    m.extend_from_slice(&tail);
    assert!(matches!(parse_message(&m), Err(DnsError::Malformed(_))));

    // A pointer that points forwards.
    let mut m = header(1);
    m.extend_from_slice(&[0xC0, 20, 0, 0]);
    m.extend_from_slice(&tail);
    m.extend_from_slice(&[1, b'a', 0]);
    assert!(matches!(parse_message(&m), Err(DnsError::Malformed(_))));

    // A 64-byte label.
    let mut m = header(1);
    m.push(64);
    m.extend_from_slice(&[b'a'; 64]);
    m.push(0);
    m.extend_from_slice(&tail);
    assert!(matches!(parse_message(&m), Err(DnsError::Malformed(_))));

    // A name over 255 bytes (five 60-byte labels).
    let mut m = header(1);
    for _ in 0..5 {
        m.push(60);
        m.extend_from_slice(&[b'a'; 60]);
    }
    m.push(0);
    m.extend_from_slice(&tail);
    assert!(matches!(parse_message(&m), Err(DnsError::Malformed(_))));

    // Too short for a header.
    assert!(parse_message(&[0; 11]).is_err());

    // A record that claims more data than is there.
    let good = fixture("kitchen.bin");
    assert!(parse_message(&good[..good.len() - 3]).is_err());
    // Every cut-off prefix is handled without a panic.
    for n in 0..good.len() {
        let _ = parse_message(&good[..n]);
    }
}

#[test]
fn random_and_damaged_input_never_panics() {
    for seed in 0..1000u32 {
        let rng = FixedRandom::new((seed % 251) as u8);
        let mut len = [0u8; 2];
        rng.fill(&mut len);
        let mut bytes = vec![0u8; (usize::from(len[0]) + usize::from(len[1])) % 300];
        rng.fill(&mut bytes);
        // Make some of them look like a response with records to reach deeper code.
        if seed % 2 == 0 && bytes.len() >= 12 {
            bytes[4] = 0;
            bytes[5] = 0;
            bytes[6] = 0;
            bytes[7] = 1 + (seed % 4) as u8;
        }
        let _ = parse_message(&bytes);
    }
    // And the real packets with one byte damaged.
    let good = fixture("living_room.bin");
    for i in 0..good.len() {
        let mut damaged = good.clone();
        damaged[i] = damaged[i].wrapping_add(0x55);
        let _ = parse_message(&damaged).map(|r| speakers(&r));
    }
}

#[test]
fn speakers_joins_names_that_differ_only_in_case() {
    let records = vec![
        Record::Ptr {
            name: "_AIRPLAY._tcp.local".into(),
            target: "Den._airplay._TCP.local".into(),
        },
        Record::Srv {
            name: "DEN._airplay._tcp.LOCAL".into(),
            port: 7000,
            target: "Den-Host.LOCAL".into(),
        },
        Record::Txt {
            name: "den._AIRPLAY._tcp.local".into(),
            entries: TXT
                .iter()
                .map(|e| {
                    let (k, v) = e.split_once('=').unwrap();
                    (k.to_uppercase(), v.to_string())
                })
                .collect(),
        },
        Record::A {
            name: "den-host.local".into(),
            addr: Ipv4Addr::new(10, 0, 0, 5),
        },
        Record::A {
            name: "DEN-HOST.local".into(),
            addr: Ipv4Addr::new(10, 0, 0, 5),
        },
    ];
    let found = speakers(&records);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "Den");
    assert_eq!(found[0].addrs, vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))]);
    assert_eq!(found[0].model, "AudioAccessory5,1");
    // A speaker without its SRV or TXT is not reported.
    assert!(speakers(&records[..1]).is_empty());
    assert!(speakers(&records[..2]).is_empty());
}

/// A fake responder: answers every packet it gets with `reply`, and counts the packets.
async fn responder<F>(reply: F) -> (SocketAddr, Arc<AtomicUsize>)
where
    F: Fn(&[u8]) -> Vec<Vec<u8>> + Send + 'static,
{
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        while let Ok((n, from)) = socket.recv_from(&mut buf).await {
            seen.fetch_add(1, Ordering::SeqCst);
            for packet in reply(&buf[..n]) {
                let _ = socket.send_to(&packet, from).await;
            }
        }
    });
    (addr, count)
}

/// The question type and name of an uncompressed one-question packet.
fn asked(packet: &[u8]) -> (u16, String) {
    let mut pos = 12;
    let mut labels = Vec::new();
    while packet[pos] != 0 {
        let len = packet[pos] as usize;
        labels.push(String::from_utf8_lossy(&packet[pos + 1..pos + 1 + len]).into_owned());
        pos += 1 + len;
    }
    (
        u16::from_be_bytes([packet[pos + 1], packet[pos + 2]]),
        labels.join("."),
    )
}

#[tokio::test]
async fn discover_via_merges_a_device_answered_in_two_packets() {
    let (addr, count) = responder(|_| {
        vec![
            // Device one answers in a single packet.
            message(&[
                ptr_rr("One"),
                srv_rr("One", "One.local"),
                txt_rr("One", &TXT),
                a_rr("One.local", [127, 0, 0, 11]),
            ]),
            // Device two sends its PTR first, then the rest.
            message(&[ptr_rr("Two")]),
            message(&[
                srv_rr("Two", "Two.local"),
                txt_rr("Two", &TXT),
                a_rr("Two.local", [127, 0, 0, 12]),
            ]),
        ]
    })
    .await;
    let found = discover_via(addr, Duration::from_millis(1700))
        .await
        .unwrap();
    assert!(count.load(Ordering::SeqCst) >= 3, "three queries sent");
    let mut names: Vec<_> = found.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["One", "Two"]);
    for s in &found {
        assert_eq!(s.port, 7000);
        assert_eq!(s.addrs.len(), 1);
        assert_eq!(s.usable(), Ok(()));
    }
}

#[tokio::test]
async fn discover_via_asks_directly_for_missing_records() {
    // The responder gives only the PTR to a PTR question, and the rest only to direct questions.
    let (addr, count) = responder(|packet| match asked(packet) {
        (12, _) => vec![message(&[ptr_rr("Solo")])],
        // As RFC 6763 section 12.2 suggests, the SRV answer carries the A record along.
        (33, name) if name.starts_with("Solo.") => vec![message(&[
            srv_rr("Solo", "Solo.local"),
            a_rr("Solo.local", [127, 0, 0, 13]),
        ])],
        (16, name) if name.starts_with("Solo.") => vec![message(&[txt_rr("Solo", &TXT)])],
        _ => vec![],
    })
    .await;
    let found = discover_via(addr, Duration::from_millis(1800))
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "Solo");
    assert_eq!(
        found[0].addrs,
        vec![IpAddr::V4(Ipv4Addr::new(127, 0, 0, 13))]
    );
    // Three queries, then the direct SRV and TXT questions.
    assert!(count.load(Ordering::SeqCst) >= 5);
}

#[tokio::test]
async fn a_silent_responder_gives_an_empty_list() {
    let (addr, count) = responder(|_| vec![]).await;
    let found = discover_via(addr, Duration::from_millis(300))
        .await
        .unwrap();
    assert!(found.is_empty());
    assert!(count.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
#[ignore = "needs a network with AirPlay speakers"]
async fn discover_live() {
    let found = lar_airplay::discovery::discover(Duration::from_millis(2500))
        .await
        .unwrap();
    for s in &found {
        println!("{s:#?}\nusable: {:?}", s.usable());
    }
}

//! Tests of `model.rs` against the fixtures.

use serde_json::Value;

use crate::model::{
    Client, Connection, Mac, ModelError, decode_name, parse_clients, parse_units, preset_name,
};

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).expect("fixture exists");
    serde_json::from_str(&text).expect("fixture is JSON")
}

fn mac(s: &str) -> Mac {
    Mac::parse(s).expect("valid MAC in test")
}

fn main_clients() -> Vec<Client> {
    parse_clients(
        &fixture("client_list_main.json"),
        Some(mac("60:83:e7:72:b4:08")),
    )
    .unwrap()
}

fn room_clients() -> Vec<Client> {
    parse_clients(&fixture("client_list_living_room.json"), None).unwrap()
}

fn by_name<'a>(clients: &'a [Client], name: &str) -> &'a Client {
    clients
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no client named {name}"))
}

#[test]
fn mac_parse_accepts_three_spellings() {
    let want = Mac([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
    assert_eq!(Mac::parse("AA-BB-CC-DD-EE-FF"), Some(want));
    assert_eq!(Mac::parse("aa:bb:cc:dd:ee:ff"), Some(want));
    assert_eq!(Mac::parse("aabbccddeeff"), Some(want));
}

#[test]
fn mac_parse_rejects_bad_text() {
    assert_eq!(Mac::parse("aabbccddeef"), None, "11 digits");
    assert_eq!(Mac::parse("aabbccddeeff0"), None, "13 digits");
    assert_eq!(Mac::parse("gg:bb:cc:dd:ee:ff"), None);
    assert_eq!(Mac::parse(""), None);
}

#[test]
fn mac_displays_lowercase_with_colons() {
    assert_eq!(mac("AA-BB-CC-00-00-0A").to_string(), "aa:bb:cc:00:00:0a");
}

#[test]
fn connection_parse_and_label() {
    assert_eq!(Connection::parse("wired"), Connection::Wired);
    assert_eq!(Connection::parse("band2_4"), Connection::Band2_4);
    assert_eq!(Connection::parse("band5"), Connection::Band5);
    assert_eq!(Connection::parse("band6"), Connection::Band6);
    assert_eq!(Connection::parse("mlo"), Connection::Other("mlo".into()));
    assert_eq!(Connection::Wired.label(), "wired");
    assert_eq!(Connection::Band2_4.label(), "2.4 GHz");
    assert_eq!(Connection::Band5.label(), "5 GHz");
    assert_eq!(Connection::Band6.label(), "6 GHz");
    assert_eq!(Connection::Other("mlo".into()).label(), "mlo");
}

#[test]
fn preset_names() {
    assert_eq!(preset_name("living_room"), "Living room");
    assert_eq!(preset_name("hallway"), "Hallway");
    assert_eq!(preset_name(""), "");
}

#[test]
fn decode_name_handles_every_fallback() {
    assert_eq!(decode_name("SGFsbHdheQ=="), "Hallway");
    assert_eq!(decode_name("QsO8cm8gRHJ1Y2tlcg=="), "Büro Drucker");
    assert_eq!(decode_name("Plain Name!"), "Plain Name!", "not base64");
    assert_eq!(decode_name("abc"), "abc", "bad length");
    assert_eq!(decode_name("/+8="), "/+8=", "decodes to invalid UTF-8");
    assert_eq!(decode_name("<Error Decoding Old Phone>"), "Old Phone");
    assert_eq!(
        decode_name("PEVycm9yIERlY29kaW5nIE9sZCBQaG9uZT4="),
        "Old Phone"
    );
    assert_eq!(decode_name(""), "");
}

#[test]
fn units_from_fixture() {
    let units = parse_units(&fixture("device_list.json")).unwrap();
    assert_eq!(units.len(), 3, "the unit with a bad MAC is skipped");

    let main = &units[0];
    assert_eq!(main.mac, mac("60:83:e7:72:b4:08"));
    assert_eq!(main.name, "Hallway", "custom nickname wins over the preset");
    assert!(main.main);
    assert_eq!(main.ip.as_deref(), Some("192.168.68.1"));
    assert_eq!(main.model, "BE63");
    assert_eq!(main.hardware, "1.0");
    assert_eq!(main.firmware, "1.3.5 Build 26071712 Rel. 18941");

    let sat = &units[1];
    assert_eq!(sat.name, "Living room", "preset key becomes a name");
    assert!(!sat.main);
    assert_eq!(sat.model, "XE75");

    let outdoor = &units[2];
    assert_eq!(
        outdoor.name, "60:83:e7:72:d2:20",
        "no nickname falls back to the MAC"
    );
    assert_eq!(outdoor.ip, None, "an unparsable IP is dropped");
    assert_eq!(outdoor.model, "X20-Outdoor");
}

#[test]
fn units_without_list_is_a_shape_error() {
    let err = parse_units(&serde_json::json!({})).unwrap_err();
    assert_eq!(err, ModelError::Shape("no device_list".into()));
}

#[test]
fn clients_main_list() {
    let clients = main_clients();
    assert_eq!(clients.len(), 5, "the client with a bad MAC is skipped");
    let unit = Some(mac("60:83:e7:72:b4:08"));
    assert!(
        clients
            .iter()
            .all(|c| c.unit == if c.online { unit } else { None }),
        "offline clients are on no unit"
    );

    let phone = by_name(&clients, "Jim's iPhone");
    assert_eq!(phone.mac, mac("aa:bb:cc:00:00:01"), "dashed upper-case MAC");
    assert_eq!(phone.ip.as_deref(), Some("192.168.68.20"));
    assert_eq!(phone.connection, Connection::Band5);
    assert_eq!(phone.interface, "main");
    assert!(phone.online);

    assert_eq!(
        by_name(&clients, "Kitchen Echo").connection,
        Connection::Band2_4
    );
    assert_eq!(
        by_name(&clients, "Büro Drucker").connection,
        Connection::Wired
    );
    assert_eq!(by_name(&clients, "Guest Laptop").interface, "guest");
    assert!(!by_name(&clients, "Thermostat").online);
}

#[test]
fn clients_other_list_covers_the_odd_cases() {
    let clients = room_clients();
    assert_eq!(clients.len(), 5);
    assert!(
        clients.iter().all(|c| c.unit.is_none()),
        "asked for default"
    );

    let pixel = by_name(&clients, "Pixel 9");
    assert_eq!(pixel.connection, Connection::Band6);
    assert_eq!(pixel.ip, None, "UNKNOWN is not an IP");

    assert_eq!(
        by_name(&clients, "Plain Name!").connection,
        Connection::Band2_4
    );

    let old = by_name(&clients, "Old Phone");
    assert!(old.online, "a missing `online` means true");

    let roku = by_name(&clients, "Roku Ultra");
    assert_eq!(roku.ip.as_deref(), Some("fe80::1"), "IPv6 is kept");
    assert_eq!(roku.connection, Connection::Other(String::new()));

    let tv = by_name(&clients, "Garage TV");
    assert_eq!(tv.ip, None, "a missing IP is None");
    assert_eq!(tv.connection, Connection::Wired);
}

#[test]
fn clients_cover_every_connection_kind() {
    let all: Vec<Client> = main_clients().into_iter().chain(room_clients()).collect();
    for want in [
        Connection::Wired,
        Connection::Band2_4,
        Connection::Band5,
        Connection::Band6,
    ] {
        assert!(all.iter().any(|c| c.connection == want), "{want:?} missing");
    }
    assert_eq!(all.len(), 10);
}

#[test]
fn clients_without_list_is_a_shape_error() {
    let err = parse_clients(&serde_json::json!({"x": 1}), None).unwrap_err();
    assert_eq!(err, ModelError::Shape("no client_list".into()));
}

#[test]
fn real_client_list_parses_when_present() {
    let path = format!(
        "{}/tests/fixtures/real_client_list.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipping: {path} does not exist yet (card L1 adds it)");
        return;
    };
    let value: Value = serde_json::from_str(&text).unwrap();
    // The capture may be the whole answer or only its `result`.
    let result = value.get("result").unwrap_or(&value);
    let list = result["client_list"].as_array().expect("client_list array");
    let clients = parse_clients(result, None).expect("real answer parses");
    assert_eq!(clients.len(), list.len(), "every real MAC is valid");
}

/// L1's anonymised capture of Jim's Deco (2026-11-11): the `default` client list.
fn real_clients() -> Vec<Client> {
    let text = include_str!("../tests/fixtures/real_client_list.json");
    let value: Value = serde_json::from_str(text).unwrap();
    parse_clients(&value, Some(Mac::parse("02-00-00-00-01-03").unwrap())).unwrap()
}

#[test]
fn real_client_list_matches_what_l1_saw() {
    let clients = real_clients();
    assert_eq!(clients.len(), 157);
    let online: Vec<&Client> = clients.iter().filter(|c| c.online).collect();
    assert_eq!(online.len(), 36);
    // Online clients keep the unit they were asked for, an IPv4 address and a known band.
    for c in &online {
        assert!(c.unit.is_some());
        assert!(c.ip.is_some(), "{c:?}");
        assert!(!matches!(c.connection, Connection::Other(_)), "{c:?}");
    }
    // Remembered offline clients: no unit, no IP, and no "undefined" connection label.
    for c in clients.iter().filter(|c| !c.online) {
        assert_eq!(c.unit, None);
        assert_eq!(c.ip, None);
        assert_eq!(c.connection.label(), "");
    }
    assert_eq!(clients[0].name, "Client 1");
    let interfaces: std::collections::BTreeSet<&str> =
        clients.iter().map(|c| c.interface.as_str()).collect();
    assert_eq!(interfaces, ["iot", "main", "mlo"].into_iter().collect());
}

#[test]
fn real_device_list_parses() {
    let text = include_str!("../tests/fixtures/real_device_list.json");
    let value: Value = serde_json::from_str(text).unwrap();
    let units = parse_units(&value).unwrap();
    assert_eq!(units.len(), 4);
    assert_eq!(units.iter().filter(|u| u.main).count(), 1);
    let models: Vec<&str> = units.iter().map(|u| u.model.as_str()).collect();
    assert_eq!(models, ["XE75", "BE63", "BE63", "X20-Outdoor"]);
    let main = units.iter().find(|u| u.main).unwrap();
    assert_eq!(main.model, "BE63");
    assert_eq!(main.firmware, "1.3.5 Build 26071712 Rel. 18941");
    assert_eq!(units[0].name, "Unit 1");
    assert_eq!(
        units[1].name, "Unit 2",
        "a preset key such as unit_2 becomes `Unit 2`"
    );
}

#[test]
fn band5_variants_and_undefined() {
    assert_eq!(Connection::parse("band5_1"), Connection::Band5);
    assert_eq!(Connection::parse("undefined").label(), "");
}

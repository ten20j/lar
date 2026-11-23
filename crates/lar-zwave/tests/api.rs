//! Tests for the Serial API builders and parsers (card FR). Reply frames are built by hand from
//! the layouts documented in `api.rs`.

use lar_zwave::api::*;
use lar_zwave::serial::frame::{Frame, FrameType};
use lar_zwave::{Error, HomeId};

fn resp(func: u8, payload: &[u8]) -> Frame {
    Frame {
        kind: FrameType::Response,
        func,
        payload: payload.to_vec(),
    }
}
fn req(func: u8, payload: &[u8]) -> Frame {
    Frame::request(func, payload.to_vec())
}

#[test]
fn simple_builders_have_exact_bytes() {
    assert_eq!(get_version().encode(), [0x01, 0x03, 0x00, 0x15, 0xE9]);
    assert_eq!(get_serial_api_capabilities().payload, Vec::<u8>::new());
    assert_eq!(get_serial_api_capabilities().func, 0x07);
    assert_eq!(memory_get_id().func, 0x20);
    assert_eq!(get_controller_capabilities().func, 0x05);
    assert_eq!(get_init_data().func, 0x02);
    assert_eq!(get_node_protocol_info(9), req(0x41, &[9]));
    assert_eq!(setup_supported(), req(0x0B, &[0x01]));
    assert_eq!(setup_rf_region(), req(0x0B, &[0x20]));
    assert_eq!(setup_node_id_type_8bit(), req(0x0B, &[0x80, 0x01]));
    assert_eq!(set_rf_receive_mode(true), req(0x10, &[1]));
    assert_eq!(set_rf_receive_mode(false), req(0x10, &[0]));
}

#[test]
fn capabilities_parse() {
    let mut p = vec![7, 21, 0x03, 0x71, 0x00, 0x04, 0x00, 0x05];
    let mut mask = [0u8; 32];
    mask[0] = 0b0000_0001; // function 0x01
    mask[1] = 0b0000_0010; // function 0x0A (byte 1, bit 1 = 8 + 1 + 1)
    mask[2] = 0b1000_0000; // function 0x18
    p.extend(mask);
    let c = parse_serial_api_capabilities(&resp(0x07, &p)).unwrap();
    assert_eq!(c.app_version, (7, 21));
    assert_eq!(c.manufacturer_id, 0x0371);
    assert_eq!(c.product_type, 0x0004);
    assert_eq!(c.product_id, 0x0005);
    assert_eq!(c.supported, vec![0x01, 0x0A, 0x18]);
    assert!(matches!(
        parse_serial_api_capabilities(&resp(0x07, &p[..5])),
        Err(Error::Protocol(_))
    ));
}

#[test]
fn version_parses() {
    let mut p = b"Z-Wave 7.21".to_vec();
    p.extend([0, 7]);
    let v = parse_version(&resp(0x15, &p)).unwrap();
    assert_eq!(v.library, "Z-Wave 7.21");
    assert_eq!(v.library_type, 7);
    // No terminator, or no type byte after it.
    assert!(parse_version(&resp(0x15, b"Z-Wave")).is_err());
    assert!(parse_version(&resp(0x15, b"Z-Wave\0")).is_err());
    assert!(parse_version(&resp(0x15, &[])).is_err());
}

#[test]
fn memory_get_id_parses() {
    let (home, node) = parse_memory_get_id(&resp(0x20, &[0xDE, 0xAD, 0xBE, 0xEF, 0x01])).unwrap();
    assert_eq!(home, HomeId(0xDEAD_BEEF));
    assert_eq!(node, 1);
    assert!(parse_memory_get_id(&resp(0x20, &[1, 2, 3, 4])).is_err());
    // A stick still in 16-bit node id mode (Jim's, as Z-Wave JS left it).
    let (home, node) =
        parse_memory_get_id(&resp(0x20, &[0xCB, 0x15, 0x44, 0xAD, 0x00, 0x01])).unwrap();
    assert_eq!((home, node), (HomeId(0xCB1544AD), 1));
}

#[test]
fn controller_capabilities_parse() {
    assert_eq!(
        parse_controller_capabilities(&resp(0x05, &[0x08])).unwrap(),
        0x08
    );
    assert!(parse_controller_capabilities(&resp(0x05, &[])).is_err());
}

#[test]
fn init_data_with_five_nodes() {
    let mut mask = [0u8; 29];
    mask[0] = 0b0001_0011; // nodes 1, 2, 5
    mask[1] = 0b0000_0001; // node 9
    mask[28] = 0b1000_0000; // node 232
    let mut p = vec![10, 0x08, 29];
    p.extend(mask);
    p.extend([7, 0]);
    let d = parse_init_data(&resp(0x02, &p)).unwrap();
    assert_eq!(d.nodes, vec![1, 2, 5, 9, 232]);
    assert_eq!(d.api_version, 10);
    assert_eq!(d.capabilities, 0x08);
    assert_eq!((d.chip_type, d.chip_version), (7, 0));
    // Chip bytes are optional.
    let d = parse_init_data(&resp(0x02, &p[..32])).unwrap();
    assert_eq!((d.chip_type, d.chip_version), (0, 0));
    // A cut-off bitmask is an error.
    assert!(parse_init_data(&resp(0x02, &p[..20])).is_err());
    assert!(parse_init_data(&resp(0x02, &[10, 8])).is_err());
}

#[test]
fn node_protocol_info_parses() {
    // Listening, routing; capability bit 2 set (specific class present); basic 4, generic 0x20.
    let i = parse_node_protocol_info(&resp(0x41, &[0xD3, 0x04, 0x00, 0x04, 0x20, 0x01])).unwrap();
    assert!(i.listening);
    assert!(!i.frequently_listening);
    assert_eq!((i.basic, i.generic, i.specific), (4, 0x20, 1));
    // A battery sensor that listens for 1,000 ms beams, with no specific class.
    let i = parse_node_protocol_info(&resp(0x41, &[0x53, 0x40, 0x00, 0x04, 0x07, 0x09])).unwrap();
    assert!(!i.listening);
    assert!(i.frequently_listening);
    assert_eq!((i.basic, i.generic, i.specific), (4, 7, 0));
    assert!(parse_node_protocol_info(&resp(0x41, &[1, 2, 3, 4])).is_err());
}

#[test]
fn setup_replies_parse() {
    // One byte: each id is its own bit. 0x01 + 0x20 + 0x80.
    assert_eq!(
        parse_setup_supported(&resp(0x0B, &[0x01, 0xA1])).unwrap(),
        vec![0x01, 0x20, 0x80]
    );
    // Several bytes: the old one-byte mask, then the extended one, where bit i of byte k is id
    // k*8+i+1. Byte 0 bits 0, 7; byte 1 bit 4 (0x0D).
    assert_eq!(
        parse_setup_supported(&resp(0x0B, &[0x01, 0xFF, 0x81, 0x10])).unwrap(),
        vec![0x01, 0x08, 0x0D]
    );
    // The real reply of Jim's stick (Z-Wave 7.23, 2026-11-12) lists Get RF Region (0x20) and
    // Set Node Id Type (0x80).
    let real = [
        0x01, 0xFF, 0x9F, 0x80, 0x37, 0x80, 0x00, 0x00, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x80, 0x00,
    ];
    let got = parse_setup_supported(&resp(0x0B, &real)).unwrap();
    assert!(got.contains(&0x20) && got.contains(&0x80), "{got:02X?}");
    // Get Supported is always listed even when the mask forgets it.
    assert_eq!(
        parse_setup_supported(&resp(0x0B, &[0x01, 0x40])).unwrap(),
        vec![0x01, 0x40]
    );
    assert!(parse_setup_supported(&resp(0x0B, &[0x01])).is_err());
    assert!(parse_setup_supported(&resp(0x0B, &[0x20, 0x01])).is_err());
    assert_eq!(
        parse_setup_rf_region(&resp(0x0B, &[0x20, 0x01])).unwrap(),
        1
    );
    assert!(parse_setup_rf_region(&resp(0x0B, &[0x00, 0x20])).is_err());
    assert!(parse_setup_rf_region(&resp(0x0B, &[0x20])).is_err());
    assert!(parse_setup_ok(&resp(0x0B, &[0x80, 0x01])).unwrap());
    assert!(!parse_setup_ok(&resp(0x0B, &[0x80, 0x00])).unwrap());
    assert!(!parse_setup_ok(&resp(0x0B, &[0x00, 0x80])).unwrap());
    assert!(parse_setup_ok(&resp(0x0B, &[0x80])).is_err());
}

#[test]
fn rf_receive_mode_parses() {
    assert!(parse_rf_receive_mode(&resp(0x10, &[1])).unwrap());
    assert!(!parse_rf_receive_mode(&resp(0x10, &[0])).unwrap());
    assert!(parse_rf_receive_mode(&resp(0x10, &[])).is_err());
}

#[test]
fn send_data_with_callback_seven() {
    let f = send_data(5, &[0x25, 0x02], 0x25, 7);
    assert_eq!(f, req(0x13, &[5, 2, 0x25, 0x02, 0x25, 7]));
    assert!(parse_send_data_response(&resp(0x13, &[1])).unwrap());
    assert!(!parse_send_data_response(&resp(0x13, &[0])).unwrap());
    assert!(parse_send_data_response(&resp(0x13, &[])).is_err());
    assert_eq!(
        parse_send_data_callback(&req(0x13, &[7, 0x00])).unwrap(),
        (7, TxStatus::Ok)
    );
    assert_eq!(
        parse_send_data_callback(&req(0x13, &[7, 0x01, 0xAA, 0xBB])).unwrap(),
        (7, TxStatus::NoAck)
    );
    assert_eq!(
        parse_send_data_callback(&req(0x13, &[7, 0x02])).unwrap().1,
        TxStatus::Fail
    );
    assert_eq!(
        parse_send_data_callback(&req(0x13, &[7, 0x04])).unwrap().1,
        TxStatus::NoRoute
    );
    assert_eq!(
        parse_send_data_callback(&req(0x13, &[7, 0x03])).unwrap().1,
        TxStatus::Other(3)
    );
    assert!(parse_send_data_callback(&req(0x13, &[7])).is_err());
}

#[test]
fn nvm_builders_and_replies() {
    assert_eq!(nvm(NvmOp::Open), req(0x2E, &[0]));
    assert_eq!(nvm(NvmOp::Close), req(0x2E, &[3]));
    assert_eq!(
        nvm(NvmOp::Read {
            offset: 0x1234,
            len: 48
        }),
        req(0x2E, &[1, 48, 0x12, 0x34])
    );
    // Open: status OK, no data, size 0x8000 where the offset sits.
    let r = parse_nvm(&resp(0x2E, &[0, 0, 0x80, 0x00])).unwrap();
    assert_eq!((r.status, r.size, r.data.len()), (0, 0x8000, 0));
    // Read: 3 data bytes at offset 0x0100.
    let r = parse_nvm(&resp(0x2E, &[0, 3, 0x01, 0x00, 9, 8, 7])).unwrap();
    assert_eq!(r.data, vec![9, 8, 7]);
    // End of file.
    let r = parse_nvm(&resp(0x2E, &[0xFF, 0, 0, 0])).unwrap();
    assert_eq!(r.status, 0xFF);
    // Announces 3 bytes, holds 1.
    assert!(parse_nvm(&resp(0x2E, &[0, 3, 0, 0, 9])).is_err());
    assert!(parse_nvm(&resp(0x2E, &[0])).is_err());
}

#[test]
fn extended_nvm_builders_and_replies() {
    assert_eq!(nvm_ext(NvmOp::Open), req(0x3D, &[0]));
    assert_eq!(nvm_ext(NvmOp::Close), req(0x3D, &[3]));
    assert_eq!(
        nvm_ext(NvmOp::Read {
            offset: 0x0001_2345,
            len: 48
        }),
        req(0x3D, &[1, 48, 0x00, 0x01, 0x23, 0x45])
    );
    // Open: status OK, 1 data byte (the sub-command bitmask), size 0x00020000.
    let r = parse_nvm_ext(&resp(0x3D, &[0, 1, 0x00, 0x02, 0x00, 0x00, 0x0B])).unwrap();
    assert_eq!((r.status, r.size, r.data), (0, 0x2_0000, vec![0x0B]));
    // Read: 3 bytes at offset 0x00010000.
    let r = parse_nvm_ext(&resp(0x3D, &[0, 3, 0, 1, 0, 0, 9, 8, 7])).unwrap();
    assert_eq!(r.data, vec![9, 8, 7]);
    assert_eq!(r.size, 0x1_0000);
    // End of file, and "sub-command not supported".
    assert_eq!(
        parse_nvm_ext(&resp(0x3D, &[0xFF, 0, 0, 0, 0, 0]))
            .unwrap()
            .status,
        0xFF
    );
    assert_eq!(parse_nvm_ext(&resp(0x3D, &[4, 0])).unwrap().status, 4);
    // Announces 3 bytes, holds 1; too short; wrong function.
    assert!(parse_nvm_ext(&resp(0x3D, &[0, 3, 0, 0, 0, 0, 9])).is_err());
    assert!(parse_nvm_ext(&resp(0x3D, &[0])).is_err());
    assert!(parse_nvm_ext(&resp(0x2E, &[0, 0, 0, 0, 0, 0])).is_err());
}

#[test]
fn add_node_requests() {
    assert_eq!(
        add_node(AddMode::Any),
        req(0x4A, &[0xC1, PAIRING_CALLBACK_ID])
    );
    assert_eq!(
        add_node(AddMode::Stop),
        req(0x4A, &[0xC5, PAIRING_CALLBACK_ID])
    );
    assert_ne!(PAIRING_CALLBACK_ID, 0);
}

#[test]
fn add_node_every_status() {
    let st = |p: &[u8]| parse_add_node_status(&req(0x4A, p));
    assert_eq!(st(&[1, 1]).unwrap(), AddStatus::Ready);
    assert_eq!(st(&[1, 2]).unwrap(), AddStatus::NodeFound);
    // Adding slave: node 9, 8 bytes follow: basic 4, generic 0x07, specific 0x01, CCs
    // 0x5E 0x9F, marker 0xEF, controlled 0x20.
    assert_eq!(
        st(&[1, 3, 9, 8, 4, 7, 1, 0x5E, 0x9F, 0xEF, 0x20, 0x00]).unwrap(),
        AddStatus::AddingSlave {
            node: 9,
            generic: 7,
            specific: 1,
            command_classes: vec![0x5E, 0x9F],
        }
    );
    // Without the marker, and with an extended id (two bytes, first kept).
    assert_eq!(
        st(&[1, 3, 9, 6, 4, 7, 1, 0x5E, 0xF1, 0x00]).unwrap(),
        AddStatus::AddingSlave {
            node: 9,
            generic: 7,
            specific: 1,
            command_classes: vec![0x5E, 0xF1],
        }
    );
    assert_eq!(st(&[1, 4, 9, 3, 1, 2, 3]).unwrap(), AddStatus::Other(4));
    assert_eq!(st(&[1, 5]).unwrap(), AddStatus::ProtocolDone);
    assert_eq!(st(&[1, 6, 9]).unwrap(), AddStatus::Done { node: 9 });
    assert_eq!(st(&[1, 6]).unwrap(), AddStatus::Done { node: 0 });
    assert_eq!(st(&[1, 7]).unwrap(), AddStatus::Failed);
    assert_eq!(st(&[1, 0x42]).unwrap(), AddStatus::Other(0x42));
    // Short or cut-off input.
    assert!(st(&[1]).is_err());
    assert!(st(&[1, 3, 9]).is_err());
    assert!(st(&[1, 3, 9, 8, 4, 7]).is_err());
    assert!(st(&[1, 3, 9, 2, 4, 7]).is_err());
}

#[test]
fn remove_node_requests_and_statuses() {
    assert_eq!(
        remove_node(RemoveMode::Any),
        req(0x4B, &[0xC1, PAIRING_CALLBACK_ID])
    );
    assert_eq!(
        remove_node(RemoveMode::Stop),
        req(0x4B, &[0xC5, PAIRING_CALLBACK_ID])
    );
    let st = |p: &[u8]| parse_remove_node_status(&req(0x4B, p));
    assert_eq!(st(&[1, 1]).unwrap(), RemoveStatus::Ready);
    assert_eq!(st(&[1, 2]).unwrap(), RemoveStatus::NodeFound);
    assert_eq!(
        st(&[1, 3, 4]).unwrap(),
        RemoveStatus::RemovingSlave { node: 4 }
    );
    assert_eq!(
        st(&[1, 4, 6]).unwrap(),
        RemoveStatus::RemovingController { node: 6 }
    );
    assert_eq!(st(&[1, 5]).unwrap(), RemoveStatus::Other(5));
    assert_eq!(st(&[1, 6]).unwrap(), RemoveStatus::Done { node: 0 });
    assert_eq!(st(&[1, 6, 4]).unwrap(), RemoveStatus::Done { node: 4 });
    assert_eq!(st(&[1, 7]).unwrap(), RemoveStatus::Failed);
    assert!(st(&[1]).is_err());
    assert!(st(&[1, 3]).is_err());
}

#[test]
fn application_command_0x04() {
    // status 0, source 5, length 4, the command, then RSSI -60.
    let cmd = [0x71, 0x05, 0x00, 0xFF];
    let mut p = vec![0x00, 5, 4];
    p.extend(cmd);
    let without = parse_application_command(&req(0x04, &p)).unwrap();
    assert_eq!(without.source, 5);
    assert_eq!(without.payload, cmd);
    assert_eq!(without.rssi, None);
    p.push((-60i8) as u8);
    let with = parse_application_command(&req(0x04, &p)).unwrap();
    assert_eq!(with.rssi, Some(-60));
    assert_eq!(with.rx_status, 0);
    // Marker values mean no reading.
    for marker in [125u8, 126, 127] {
        *p.last_mut().unwrap() = marker;
        assert_eq!(
            parse_application_command(&req(0x04, &p)).unwrap().rssi,
            None
        );
    }
    // Cut short.
    assert!(parse_application_command(&req(0x04, &[0, 5, 4, 1, 2])).is_err());
    assert!(parse_application_command(&req(0x04, &[0, 5])).is_err());
}

#[test]
fn application_command_0xa8() {
    // status 4 (broadcast), dst 1, src 7, length 3, command, multicast length 0, RSSI -70.
    let mut p = vec![0x04, 1, 7, 3, 0x20, 0x01, 0xFF, 0];
    let without = parse_application_command(&req(0xA8, &p)).unwrap();
    assert_eq!(without.source, 7);
    assert_eq!(without.rx_status, 4);
    assert_eq!(without.payload, [0x20, 0x01, 0xFF]);
    assert_eq!(without.rssi, None);
    p.push((-70i8) as u8);
    assert_eq!(
        parse_application_command(&req(0xA8, &p)).unwrap().rssi,
        Some(-70)
    );
    // A multicast list of 2 bytes sits before the RSSI.
    let p = vec![0x08, 1, 7, 1, 0x20, 2, 3, 4, (-50i8) as u8];
    let m = parse_application_command(&req(0xA8, &p)).unwrap();
    assert_eq!(m.rssi, Some(-50));
    assert_eq!(m.payload, [0x20]);
    // The multicast list is cut short, or missing.
    assert!(parse_application_command(&req(0xA8, &[0, 1, 7, 1, 0x20, 2, 3])).is_err());
    assert!(parse_application_command(&req(0xA8, &[0, 1, 7, 1, 0x20])).is_err());
    assert!(parse_application_command(&req(0xA8, &[0, 1, 7])).is_err());
}

#[test]
fn a_parser_rejects_a_frame_of_another_function() {
    assert!(parse_version(&resp(0x20, b"Z-Wave\0\x07")).is_err());
    assert!(parse_application_command(&req(0x13, &[0, 5, 1, 0x20])).is_err());
}

#[test]
fn every_builder_stays_inside_allowed() {
    let frames = [
        get_serial_api_capabilities(),
        get_version(),
        memory_get_id(),
        get_controller_capabilities(),
        get_init_data(),
        get_node_protocol_info(3),
        setup_supported(),
        setup_rf_region(),
        setup_node_id_type_8bit(),
        set_rf_receive_mode(true),
        set_rf_receive_mode(false),
        send_data(2, &[1], 0x25, 1),
        nvm(NvmOp::Open),
        nvm(NvmOp::Read { offset: 0, len: 1 }),
        nvm(NvmOp::Close),
        nvm_ext(NvmOp::Open),
        nvm_ext(NvmOp::Read { offset: 0, len: 1 }),
        nvm_ext(NvmOp::Close),
        add_node(AddMode::Any),
        add_node(AddMode::Stop),
        remove_node(RemoveMode::Any),
        remove_node(RemoveMode::Stop),
        soft_reset(),
    ];
    for f in &frames {
        assert!(ALLOWED.contains(&f.func), "0x{:02X} not allowed", f.func);
        assert_eq!(f.kind, FrameType::Request);
    }
}

#[test]
fn dangerous_functions_are_not_allowed_and_have_no_name() {
    // SetDefault, and the failed-node functions (D62).
    for id in [0x42u8, 0x61, 0x63] {
        assert!(!ALLOWED.contains(&id));
    }
    // No constant in `func` carries them either.
    let named = [
        func::GET_SERIAL_API_INIT_DATA,
        func::APPLICATION_COMMAND_HANDLER,
        func::GET_CONTROLLER_CAPABILITIES,
        func::GET_SERIAL_API_CAPABILITIES,
        func::SERIAL_API_SETUP,
        func::SET_RF_RECEIVE_MODE,
        func::SEND_DATA,
        func::GET_VERSION,
        func::MEMORY_GET_ID,
        func::NVM_BACKUP_RESTORE,
        func::NVM_EXT_BACKUP_RESTORE,
        func::GET_NODE_PROTOCOL_INFO,
        func::APPLICATION_UPDATE,
        func::ADD_NODE_TO_NETWORK,
        func::REMOVE_NODE_FROM_NETWORK,
        func::BRIDGE_APPLICATION_COMMAND_HANDLER,
    ];
    for id in [0x42u8, 0x61, 0x63] {
        assert!(!named.contains(&id));
    }
    // And the NVM builder never writes: no sub-command 2 comes out of it.
    for op in [NvmOp::Open, NvmOp::Close, NvmOp::Read { offset: 9, len: 9 }] {
        assert_ne!(nvm(op).payload[0], 0x02);
        assert_ne!(nvm_ext(op).payload[0], 0x02);
    }
}

#[test]
fn soft_reset_is_a_bare_request_for_function_0x08() {
    let f = soft_reset();
    assert_eq!(f.func, 0x08);
    assert_eq!(f.kind, FrameType::Request);
    assert!(f.payload.is_empty());
}

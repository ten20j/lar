//! Tests for the fake stick. The host here is made of raw bytes: it has its own tiny encoder and
//! decoder, so nothing from `lar-zwave` is involved.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use mock_zwave::{Fault, MockConfig, MockNode, MockStick};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;

fn config() -> MockConfig {
    MockConfig {
        home_id: 0xCAFE_F00D,
        own_node: 1,
        library: "Z-Wave 7.21".to_string(),
        chip: (7, 0),
        nodes: vec![MockNode {
            id: 2,
            listening: false,
            generic: 0x07,
            specific: 0x01,
            nif: vec![0x71, 0x80],
        }],
        nvm: (0..600u32).map(|i| (i % 251) as u8).collect(),
        supports_node_id_setup: true,
        supports_nvm_ext: true,
    }
}

fn frame(kind: u8, func: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0x01, u8::try_from(payload.len() + 3).unwrap(), kind, func];
    f.extend_from_slice(payload);
    let sum = f[1..].iter().fold(0xFF, |a, b| a ^ b);
    f.push(sum);
    f
}

struct Host {
    io: DuplexStream,
}

impl Host {
    async fn send(&mut self, func: u8, payload: &[u8]) {
        self.io.write_all(&frame(0, func, payload)).await.unwrap();
    }

    async fn byte(&mut self) -> u8 {
        let mut b = [0u8; 1];
        tokio::time::timeout(Duration::from_secs(2), self.io.read_exact(&mut b))
            .await
            .expect("timed out waiting for a byte")
            .unwrap();
        b[0]
    }

    async fn expect_none(&mut self, ms: u64) {
        let mut b = [0u8; 1];
        let r = tokio::time::timeout(Duration::from_millis(ms), self.io.read_exact(&mut b)).await;
        assert!(r.is_err(), "unexpected byte {b:?}");
    }

    /// Reads a frame without checking the checksum: (kind, func, payload, checksum_ok).
    async fn raw_frame(&mut self) -> (u8, u8, Vec<u8>, bool) {
        assert_eq!(self.byte().await, 0x01, "SOF");
        let len = usize::from(self.byte().await);
        let mut rest = Vec::new();
        for _ in 0..len {
            rest.push(self.byte().await);
        }
        let sum = rest[..len - 1]
            .iter()
            .fold(0xFF ^ (len as u8), |a, b| a ^ b);
        (
            rest[0],
            rest[1],
            rest[2..len - 1].to_vec(),
            sum == rest[len - 1],
        )
    }

    /// Reads a good frame and ACKs it.
    async fn frame(&mut self) -> (u8, u8, Vec<u8>) {
        let (k, f, p, ok) = self.raw_frame().await;
        assert!(ok, "bad checksum");
        self.io.write_all(&[ACK]).await.unwrap();
        (k, f, p)
    }

    /// Sends a request and checks that the ACK comes first; returns the response payload.
    async fn call(&mut self, func: u8, payload: &[u8]) -> Vec<u8> {
        self.send(func, payload).await;
        assert_eq!(self.byte().await, ACK);
        let (kind, f, p) = self.frame().await;
        assert_eq!((kind, f), (1, func));
        p
    }
}

fn start() -> (MockStick, Host) {
    let (stick, io) = MockStick::spawn(config());
    (stick, Host { io })
}

#[tokio::test]
async fn get_version_gets_ack_and_good_response() {
    let (stick, mut host) = start();
    host.io
        .write_all(&[0x01, 0x03, 0x00, 0x15, 0xE9])
        .await
        .unwrap();
    assert_eq!(host.byte().await, ACK);
    let (kind, func, p, ok) = host.raw_frame().await;
    assert!(ok);
    assert_eq!((kind, func), (1, 0x15));
    assert_eq!(&p[..11], b"Z-Wave 7.21");
    assert_eq!(p.len(), 13);
    host.io.write_all(&[ACK]).await.unwrap();
    assert_eq!(stick.functions(), vec![0x15]);
}

#[tokio::test]
async fn identity_functions_answer() {
    let (_stick, mut host) = start();
    assert_eq!(host.call(0x20, &[]).await, vec![0xCA, 0xFE, 0xF0, 0x0D, 1]);
    let init = host.call(0x02, &[]).await;
    assert_eq!(init[2], 29);
    assert_eq!(init[3], 0b11); // nodes 1 and 2
    assert_eq!(&init[32..], &[7, 0]);
    let caps = host.call(0x07, &[]).await;
    assert_eq!(caps.len(), 40);
    let has = |f: usize| caps[8 + (f - 1) / 8] & (1 << ((f - 1) % 8)) != 0;
    assert!(has(0x13) && has(0x2E) && has(0x3D) && !has(0x42));
    let info = host.call(0x41, &[2]).await;
    assert_eq!(&info[3..], &[0x04, 0x07, 0x01]);
    assert_eq!(host.call(0x41, &[9]).await, vec![0; 6]);
    assert_eq!(host.call(0x05, &[]).await.len(), 1);
}

#[tokio::test]
async fn bad_host_checksum_gets_nak() {
    let (_stick, mut host) = start();
    host.io
        .write_all(&[0x01, 0x03, 0x00, 0x15, 0x00])
        .await
        .unwrap();
    assert_eq!(host.byte().await, NAK);
}

#[tokio::test]
async fn setup_rf_and_node_id_size() {
    let (stick, mut host) = start();
    assert_eq!(stick.node_id_bits(), 16);
    assert!(!stick.rf_on());
    let supported = host.call(0x0B, &[0x01]).await;
    assert_eq!(supported[0], 0x01);
    assert_ne!(supported[1] & 0x80, 0);
    assert_eq!(host.call(0x0B, &[0x80, 1]).await, vec![0x80, 1]);
    assert_eq!(stick.node_id_bits(), 8);
    assert_eq!(host.call(0x10, &[1]).await, vec![1]);
    assert!(stick.rf_on());
    assert_eq!(host.call(0x10, &[0]).await, vec![1]);
    assert!(!stick.rf_on());
}

#[tokio::test]
async fn setup_without_node_id_command() {
    let mut cfg = config();
    cfg.supports_node_id_setup = false;
    let (stick, io) = MockStick::spawn(cfg);
    let mut host = Host { io };
    let supported = host.call(0x0B, &[0x01]).await;
    assert_eq!(supported[1] & 0x80, 0);
    assert_eq!(host.call(0x0B, &[0x80, 1]).await, vec![0x00, 0x80]);
    assert_eq!(stick.node_id_bits(), 16);
}

#[tokio::test]
async fn send_data_response_callback_then_responder_frame() {
    let (stick, mut host) = start();
    stick.set_responder(
        2,
        Box::new(|node, data| {
            assert_eq!((node, data), (2, &[0x80u8, 0x02][..]));
            vec![vec![0x80, 0x03, 55]]
        }),
    );
    // node 2, 2 bytes (Battery Get), tx options 0x25, callback id 7
    host.send(0x13, &[2, 2, 0x80, 0x02, 0x25, 7]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (1, 0x13, vec![1]));
    let (kind, func, cb) = host.frame().await;
    assert_eq!((kind, func), (0, 0x13));
    assert_eq!(&cb[..2], &[7, 0]);
    assert_eq!(host.frame().await, (0, 0x04, vec![0, 2, 3, 0x80, 0x03, 55]));
    assert_eq!(stick.sent(), vec![(2, vec![0x80, 0x02])]);
    let seen = stick.wait_sent(1, Duration::from_millis(50)).await;
    assert_eq!(seen.len(), 1);
    // Asking for more than will come returns what there is, after the timeout.
    let t = Instant::now();
    assert_eq!(
        stick.wait_sent(2, Duration::from_millis(100)).await.len(),
        1
    );
    assert!(t.elapsed() >= Duration::from_millis(90));
}

#[tokio::test]
async fn inject_waits_for_the_host_ack() {
    let (stick, mut host) = start();
    let s2 = stick.clone();
    let task = tokio::spawn(async move { s2.inject(2, &[0x80, 0x03, 100]).await });
    let (kind, func, p, ok) = host.raw_frame().await;
    assert!(ok);
    assert_eq!((kind, func, p), (0, 0x04, vec![0, 2, 3, 0x80, 0x03, 100]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!task.is_finished(), "inject returned before the ACK");
    host.io.write_all(&[ACK]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();

    let s3 = stick.clone();
    let task = tokio::spawn(async move { s3.inject_bridge(2, &[0x80, 0x03, 90]).await });
    let (kind, func, p) = host.frame().await;
    assert_eq!((kind, func), (0, 0xA8));
    assert_eq!(&p[..7], &[0, 1, 2, 3, 0x80, 0x03, 90]);
    task.await.unwrap();
}

#[tokio::test]
async fn unacked_inject_is_sent_again_after_a_nak() {
    let (stick, mut host) = start();
    let task = tokio::spawn(async move { stick.inject(2, &[0x80, 0x03, 1]).await });
    let first = host.raw_frame().await;
    host.io.write_all(&[NAK]).await.unwrap();
    // The specification waits 100 ms + 1,000 ms before the first retransmission.
    let second = host.raw_frame().await;
    assert_eq!(first, second);
    host.io.write_all(&[ACK]).await.unwrap();
    task.await.unwrap();
}

#[tokio::test]
async fn fault_drop_next_ack() {
    let (stick, mut host) = start();
    stick.fault(Fault::DropNextAck);
    host.send(0x15, &[]).await;
    host.expect_none(150).await;
    assert!(stick.functions().is_empty());
    assert_eq!(host.call(0x15, &[]).await.len(), 13);
    assert_eq!(stick.functions(), vec![0x15]);
}

#[tokio::test]
async fn fault_nak_and_can() {
    let (stick, mut host) = start();
    stick.fault(Fault::NakNext);
    stick.fault(Fault::CanNext);
    host.send(0x15, &[]).await;
    assert_eq!(host.byte().await, NAK);
    host.send(0x15, &[]).await;
    assert_eq!(host.byte().await, CAN);
    assert_eq!(host.call(0x15, &[]).await.len(), 13);
    assert_eq!(stick.functions(), vec![0x15]);
}

#[tokio::test]
async fn fault_corrupt_checksum_then_clean_resend() {
    let (stick, mut host) = start();
    stick.fault(Fault::CorruptNextChecksum);
    host.send(0x15, &[]).await;
    assert_eq!(host.byte().await, ACK);
    let (_, _, _, ok) = host.raw_frame().await;
    assert!(!ok);
    host.io.write_all(&[NAK]).await.unwrap();
    let (_, func, _, ok) = host.raw_frame().await;
    assert!(ok);
    assert_eq!(func, 0x15);
    host.io.write_all(&[ACK]).await.unwrap();
    drop(stick);
}

#[tokio::test]
async fn fault_reject_send_data() {
    let (stick, mut host) = start();
    stick.fault(Fault::RejectNextSendData);
    host.send(0x13, &[2, 1, 0x20, 0x25, 3]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (1, 0x13, vec![0]));
    host.expect_none(100).await; // no callback
    assert_eq!(stick.sent().len(), 1);
}

#[tokio::test]
async fn fault_fail_send_data_callback() {
    let (stick, mut host) = start();
    stick.set_responder(2, Box::new(|_, _| vec![vec![0x20, 0x03, 0xFF]]));
    stick.fault(Fault::FailNextSendDataCallback);
    host.send(0x13, &[2, 1, 0x20, 0x25, 9]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (1, 0x13, vec![1]));
    let (_, _, cb) = host.frame().await;
    assert_eq!(cb[0], 9);
    assert_ne!(cb[1], 0);
    host.expect_none(100).await; // a failed send gets no reply from the node
}

#[tokio::test]
async fn fault_slow_response() {
    let (_stick, mut host) = start();
    _stick.fault(Fault::SlowNextResponse(Duration::from_millis(250)));
    host.send(0x15, &[]).await;
    assert_eq!(host.byte().await, ACK); // the ACK is not delayed
    let t = Instant::now();
    host.frame().await;
    assert!(t.elapsed() >= Duration::from_millis(240));
}

#[tokio::test]
async fn nvm_reads_return_the_configured_bytes() {
    let (_stick, mut host) = start();
    let open = host.call(0x2E, &[0]).await;
    assert_eq!(open, vec![0, 0, 0x02, 0x58]); // 600 bytes
    let mut got = Vec::new();
    loop {
        let off = u16::try_from(got.len()).unwrap();
        let r = host
            .call(0x2E, &[1, 128, (off >> 8) as u8, off as u8])
            .await;
        assert_eq!(r[2..4], off.to_be_bytes());
        got.extend_from_slice(&r[4..]);
        assert_eq!(usize::from(r[1]), r.len() - 4);
        if r[0] == 0xFF {
            break;
        }
        assert_eq!(r[0], 0);
    }
    assert_eq!(got, config().nvm);
    assert_eq!(host.call(0x2E, &[3]).await[0], 0);
}

#[tokio::test]
async fn extended_nvm_reads_use_32_bit_offsets() {
    let (_stick, mut host) = start();
    let open = host.call(0x3D, &[0]).await;
    assert_eq!(open, vec![0, 1, 0, 0, 0x02, 0x58, 0x0B]);
    let mut got = Vec::new();
    loop {
        let off = u32::try_from(got.len()).unwrap();
        let mut req = vec![1, 200];
        req.extend_from_slice(&off.to_be_bytes());
        let r = host.call(0x3D, &req).await;
        assert_eq!(r[2..6], off.to_be_bytes());
        assert_eq!(usize::from(r[1]), r.len() - 6);
        got.extend_from_slice(&r[6..]);
        if r[0] == 0xFF {
            break;
        }
        assert_eq!(r[0], 0);
    }
    assert_eq!(got, config().nvm);
    assert_eq!(host.call(0x3D, &[3]).await[0], 0);
    // No write sub-command.
    assert_eq!(host.call(0x3D, &[2, 1, 0, 0, 0, 0, 7]).await[0], 4);
}

#[tokio::test]
async fn extended_nvm_can_be_switched_off() {
    let mut cfg = config();
    cfg.supports_nvm_ext = false;
    let (stick, io) = MockStick::spawn(cfg);
    let mut host = Host { io };
    let caps = host.call(0x07, &[]).await;
    assert_eq!(caps[8 + 0x3C / 8] & (1 << (0x3C % 8)), 0);
    // An unsupported function is ACKed and recorded, with no answer.
    host.send(0x3D, &[0]).await;
    assert_eq!(host.byte().await, ACK);
    host.expect_none(100).await;
    assert_eq!(stick.functions(), vec![0x07, 0x3D]);
}

#[tokio::test]
async fn unknown_function_is_acked_and_recorded() {
    let (stick, mut host) = start();
    host.send(0x99, &[1, 2, 3]).await;
    assert_eq!(host.byte().await, ACK);
    host.expect_none(100).await;
    assert_eq!(host.call(0x15, &[]).await.len(), 13);
    assert_eq!(stick.functions(), vec![0x99, 0x15]);
}

#[tokio::test]
async fn functions_keep_their_order() {
    let (stick, mut host) = start();
    for f in [0x15u8, 0x07, 0x20, 0x05, 0x02] {
        host.call(f, &[]).await;
    }
    assert_eq!(stick.functions(), vec![0x15, 0x07, 0x20, 0x05, 0x02]);
}

fn ring_sensor(id: u8) -> MockNode {
    MockNode {
        id,
        listening: false,
        generic: 0x07,
        specific: 0x01,
        nif: vec![0x5E, 0x9F],
    }
}

#[tokio::test]
async fn arm_join_gives_the_status_sequence_and_adds_the_node() {
    let (stick, mut host) = start();
    stick.arm_join(ring_sensor(5));
    host.send(0x4A, &[0xC1, 11]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4A, vec![11, 1, 0, 0]));
    assert_eq!(host.frame().await, (0, 0x4A, vec![11, 2, 0, 0]));
    assert_eq!(
        host.frame().await,
        (0, 0x4A, vec![11, 3, 5, 5, 0x04, 0x07, 0x01, 0x5E, 0x9F])
    );
    assert_eq!(host.frame().await, (0, 0x4A, vec![11, 5, 0, 0]));
    host.send(0x4A, &[0x05, 12]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4A, vec![12, 6, 5, 0]));
    let init = host.call(0x02, &[]).await;
    assert_eq!(init[3], 0b11 | 0b1_0000);
}

#[tokio::test]
async fn join_with_nothing_armed_fails_when_the_wait_ends_and_late_arming_works() {
    let (stick, mut host) = start();
    host.send(0x4A, &[0xC1, 1]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4A, vec![1, 1, 0, 0]));
    host.send(0x4A, &[0x05, 2]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4A, vec![2, 7, 0, 0]));

    // Armed after the wait began.
    host.send(0x4A, &[0xC1, 3]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4A, vec![3, 1, 0, 0]));
    stick.arm_join(ring_sensor(6));
    assert_eq!(host.frame().await.2[..2], [3, 2]);
    assert_eq!(host.frame().await.2[..2], [3, 3]);
    assert_eq!(host.frame().await.2[..2], [3, 5]);
}

#[tokio::test]
async fn arm_leave_removes_the_node() {
    let (stick, mut host) = start();
    stick.arm_leave(2);
    host.send(0x4B, &[0xC1, 4]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4B, vec![4, 1, 0, 0]));
    assert_eq!(host.frame().await, (0, 0x4B, vec![4, 2, 0, 0]));
    assert_eq!(host.frame().await, (0, 0x4B, vec![4, 3, 2, 0]));
    host.send(0x4B, &[0x05, 5]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4B, vec![5, 6, 2, 0]));
    let init = host.call(0x02, &[]).await;
    assert_eq!(init[3], 0b01); // only the controller is left

    // Nothing armed: the wait ends in "failed".
    host.send(0x4B, &[0xC1, 6]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4B, vec![6, 1, 0, 0]));
    host.send(0x4B, &[0x05, 7]).await;
    assert_eq!(host.byte().await, ACK);
    assert_eq!(host.frame().await, (0, 0x4B, vec![7, 7, 0, 0]));
    drop(stick);
}

#[tokio::test]
async fn close_ends_the_stream() {
    let (stick, mut host) = start();
    stick.close();
    let mut b = [0u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(1), host.io.read(&mut b))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 0);
    // Injecting into a closed stick returns at once.
    stick.inject(2, &[1]).await;
}

#[tokio::test]
async fn pty_path_opens_and_talks() {
    let (stick, path) = MockStick::spawn_pty(config()).unwrap();
    let job = tokio::task::spawn_blocking(move || {
        let mut f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        f.write_all(&[0x01, 0x03, 0x00, 0x15, 0xE9]).unwrap();
        // ACK, then SOF LEN, then LEN more bytes (LEN is 16 for GetVersion's 13-byte payload).
        let mut head = [0u8; 3];
        f.read_exact(&mut head).unwrap();
        assert_eq!(head[0], ACK);
        assert_eq!(head[1], 0x01);
        let mut rest = vec![0u8; usize::from(head[2])];
        f.read_exact(&mut rest).unwrap();
        f.write_all(&[ACK]).unwrap();
        rest
    });
    let rest = tokio::time::timeout(Duration::from_secs(3), job)
        .await
        .expect("the pty did not answer")
        .unwrap();
    assert_eq!(rest[1], 0x15);
    assert_eq!(&rest[2..13], b"Z-Wave 7.21");
    assert_eq!(stick.functions(), vec![0x15]);
}

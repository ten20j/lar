//! Tests for the fake Dyson, with a tiny raw-packet client so they don't depend on `lar_mqtt::connect`.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::process::{Command, Stdio};
use std::time::Duration;

use lar_mqtt::packet::{Connect, Decoder, Packet, Publish};
use lar_mqtt::{ConnectReturnCode, Protocol, QoS};
use mock_dyson::{DeviceSpec, MockDyson};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const SERIAL: &str = "AB1-US-ABC1234A";
const CRED: &str = "secret";
const STATUS: &str = "455/AB1-US-ABC1234A/status/current";
const COMMAND: &str = "455/AB1-US-ABC1234A/command";

fn spec() -> DeviceSpec {
    DeviceSpec {
        serial: SERIAL.to_string(),
        credential: CRED.to_string(),
        product_type: "455".to_string(),
    }
}

async fn mock() -> MockDyson {
    mock_dyson::start("127.0.0.1:0".parse().unwrap(), spec())
        .await
        .unwrap()
}

enum Ev {
    Packet(Packet),
    Closed,
    Timeout,
}

struct Client {
    stream: TcpStream,
    decoder: Decoder,
    queue: VecDeque<Packet>,
}

impl Client {
    async fn open(addr: SocketAddr) -> Self {
        Self {
            stream: TcpStream::connect(addr).await.unwrap(),
            decoder: Decoder::new(256 * 1024),
            queue: VecDeque::new(),
        }
    }

    async fn send(&mut self, p: &Packet) {
        let mut b = Vec::new();
        p.encode(&mut b).unwrap();
        self.stream.write_all(&b).await.unwrap();
    }

    async fn next(&mut self, wait: Duration) -> Ev {
        loop {
            if let Some(p) = self.queue.pop_front() {
                return Ev::Packet(p);
            }
            let mut buf = [0u8; 4096];
            match tokio::time::timeout(wait, self.stream.read(&mut buf)).await {
                Err(_) => return Ev::Timeout,
                Ok(Ok(0) | Err(_)) => return Ev::Closed,
                Ok(Ok(n)) => self.queue.extend(self.decoder.feed(&buf[..n]).unwrap()),
            }
        }
    }

    async fn packet(&mut self) -> Packet {
        match self.next(Duration::from_secs(2)).await {
            Ev::Packet(p) => p,
            Ev::Closed => panic!("closed while waiting for a packet"),
            Ev::Timeout => panic!("timed out waiting for a packet"),
        }
    }

    async fn connect_with(
        &mut self,
        protocol: Protocol,
        id: &str,
        user: &str,
        pass: &str,
    ) -> ConnectReturnCode {
        self.send(&Packet::Connect(Connect {
            protocol,
            client_id: id.to_string(),
            clean_session: true,
            keep_alive_secs: 60,
            username: Some(user.to_string()),
            password: Some(pass.as_bytes().to_vec()),
        }))
        .await;
        match self.packet().await {
            Packet::ConnAck { code, .. } => code,
            other => panic!("expected CONNACK, got {other:?}"),
        }
    }

    async fn login(addr: SocketAddr) -> Self {
        let mut c = Self::open(addr).await;
        let code = c.connect_with(Protocol::V31, "client1", SERIAL, CRED).await;
        assert_eq!(code, ConnectReturnCode::Accepted);
        c
    }

    async fn subscribe(&mut self) {
        self.send(&Packet::Subscribe {
            pkid: 1,
            topics: vec![(STATUS.to_string(), QoS::AtMostOnce)],
        })
        .await;
        assert_eq!(
            self.packet().await,
            Packet::SubAck {
                pkid: 1,
                granted: vec![Some(QoS::AtMostOnce)]
            }
        );
    }

    async fn command(&mut self, body: &Value, qos: QoS) {
        let pkid = (qos == QoS::AtLeastOnce).then_some(7);
        self.send(&Packet::Publish(Publish {
            dup: false,
            qos,
            retain: false,
            topic: COMMAND.to_string(),
            pkid,
            payload: body.to_string().into_bytes(),
        }))
        .await;
    }

    /// The next status message as JSON.
    async fn status(&mut self) -> Value {
        match self.packet().await {
            Packet::Publish(p) => {
                assert_eq!(p.topic, STATUS);
                serde_json::from_slice(&p.payload).unwrap()
            }
            other => panic!("expected PUBLISH, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn refuses_bad_credentials_protocols_and_long_ids() {
    let m = mock().await;
    let mut c = Client::open(m.addr).await;
    assert_eq!(
        c.connect_with(Protocol::V31, "x", SERIAL, "wrong").await,
        ConnectReturnCode::BadCredentials
    );
    assert!(matches!(c.next(Duration::from_secs(2)).await, Ev::Closed));

    let mut c = Client::open(m.addr).await;
    assert_eq!(
        c.connect_with(Protocol::V31, "x", "OTHER", CRED).await,
        ConnectReturnCode::BadCredentials
    );

    m.handle.set_protocols(&[3]);
    let mut c = Client::open(m.addr).await;
    assert_eq!(
        c.connect_with(Protocol::V311, "x", SERIAL, CRED).await,
        ConnectReturnCode::UnacceptableProtocol
    );

    let long = "a".repeat(24);
    let mut c = Client::open(m.addr).await;
    assert_eq!(
        c.connect_with(Protocol::V31, &long, SERIAL, CRED).await,
        ConnectReturnCode::IdentifierRejected
    );
    // 3.1.1 has no 23-character limit.
    m.handle.set_protocols(&[3, 4]);
    let mut c = Client::open(m.addr).await;
    assert_eq!(
        c.connect_with(Protocol::V311, &long, SERIAL, CRED).await,
        ConnectReturnCode::Accepted
    );
    assert_eq!(m.handle.connections(), 1);
    m.stop().await;
}

#[tokio::test]
async fn refuses_other_topics() {
    let m = mock().await;
    let mut c = Client::login(m.addr).await;
    c.send(&Packet::Subscribe {
        pkid: 5,
        topics: vec![
            (
                "455/OTHER-SERIAL/status/current".to_string(),
                QoS::AtMostOnce,
            ),
            (STATUS.to_string(), QoS::AtMostOnce),
            ("#".to_string(), QoS::AtMostOnce),
        ],
    })
    .await;
    assert_eq!(
        c.packet().await,
        Packet::SubAck {
            pkid: 5,
            granted: vec![None, Some(QoS::AtMostOnce), None]
        }
    );
    m.stop().await;
}

#[tokio::test]
async fn answers_current_state_and_environment() {
    let m = mock().await;
    let mut c = Client::login(m.addr).await;
    c.subscribe().await;
    c.command(
        &json!({"msg":"REQUEST-CURRENT-STATE","time":"2026-11-08T14:45:00Z"}),
        QoS::AtMostOnce,
    )
    .await;
    let v = c.status().await;
    assert_eq!(v["msg"], "CURRENT-STATE");
    assert_eq!(v["mode-reason"], "LAPP");
    assert_eq!(v["state-reason"], "MODE");
    assert!(v["time"].as_str().unwrap().ends_with('Z'));
    let ps = v["product-state"].as_object().unwrap();
    let expect = [
        ("fmod", "FAN"),
        ("fnsp", "0004"),
        ("oson", "OFF"),
        ("nmod", "OFF"),
        ("hmod", "HEAT"),
        ("hsta", "HEAT"),
        ("hmax", "2950"),
        ("tilt", "OK"),
        ("ffoc", "OFF"),
        ("rhtm", "ON"),
        ("qtar", "0003"),
        ("filf", "3500"),
        ("ercd", "NONE"),
        ("wacd", "NONE"),
    ];
    assert_eq!(ps.len(), expect.len());
    for (k, val) in expect {
        assert_eq!(ps[k], val, "field {k}");
    }

    m.handle.set_env("tact", "2800");
    c.command(
        &json!({"msg":"REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA"}),
        QoS::AtMostOnce,
    )
    .await;
    let v = c.status().await;
    assert_eq!(v["msg"], "ENVIRONMENTAL-CURRENT-SENSOR-DATA");
    assert_eq!(
        v["data"],
        json!({"tact":"2800","hact":"0045","pact":"0002","vact":"0001","sltm":"OFF"})
    );

    // Unknown messages are ignored.
    c.command(&json!({"msg":"WHATEVER"}), QoS::AtMostOnce).await;
    assert!(matches!(
        c.next(Duration::from_millis(150)).await,
        Ev::Timeout
    ));
    m.stop().await;
}

#[tokio::test]
async fn state_set_acks_then_changes() {
    let m = mock().await;
    m.handle.set_apply_delay(Duration::from_millis(100));
    let mut c = Client::login(m.addr).await;
    c.subscribe().await;
    c.command(
        &json!({"msg":"STATE-SET","time":"2026-11-08T14:45:00Z","mode-reason":"LAPP","data":{"hmod":"OFF"}}),
        QoS::AtLeastOnce,
    )
    .await;
    assert_eq!(c.packet().await, Packet::PubAck { pkid: 7 });
    // Nothing has changed yet: the device takes a moment.
    assert_eq!(m.handle.product()["hmod"], "HEAT");
    let v = c.status().await;
    assert_eq!(v["msg"], "STATE-CHANGE");
    let ps = &v["product-state"];
    assert_eq!(ps["hmod"], json!(["HEAT", "OFF"]));
    assert_eq!(ps["hsta"], json!(["HEAT", "OFF"]));
    assert_eq!(ps["fmod"], json!(["FAN", "FAN"]));
    assert_eq!(ps["hmax"], json!(["2950", "2950"]));
    assert_eq!(ps.as_object().unwrap().len(), 14);
    assert_eq!(m.handle.product()["hmod"], "OFF");
    assert_eq!(m.handle.product()["hsta"], "OFF");
    m.stop().await;
}

#[tokio::test]
async fn heating_follows_mode_and_room_temperature() {
    let m = mock().await;
    m.handle.set_apply_delay(Duration::ZERO);
    let mut c = Client::login(m.addr).await;
    c.subscribe().await;
    // Room above target: not heating.
    m.handle.set_env("tact", "3000");
    let v = c.status().await;
    assert_eq!(v["product-state"]["hsta"], json!(["HEAT", "OFF"]));
    // Device off stays not heating; back on with a higher target heats again.
    c.command(
        &json!({"msg":"STATE-SET","data":{"fmod":"FAN","hmod":"HEAT","hmax":"3100"}}),
        QoS::AtLeastOnce,
    )
    .await;
    assert_eq!(c.packet().await, Packet::PubAck { pkid: 7 });
    let v = c.status().await;
    assert_eq!(v["product-state"]["hsta"], json!(["OFF", "HEAT"]));
    m.handle.set_product("fmod", "OFF");
    let v = c.status().await;
    assert_eq!(v["product-state"]["fmod"], json!(["FAN", "OFF"]));
    assert_eq!(v["product-state"]["hsta"], json!(["HEAT", "OFF"]));
    m.stop().await;
}

#[tokio::test]
async fn ignore_state_set_acks_but_changes_nothing() {
    let m = mock().await;
    m.handle.set_apply_delay(Duration::from_millis(20));
    m.handle.ignore_state_set(true);
    let mut c = Client::login(m.addr).await;
    c.subscribe().await;
    c.command(
        &json!({"msg":"STATE-SET","data":{"hmod":"OFF"}}),
        QoS::AtLeastOnce,
    )
    .await;
    assert_eq!(c.packet().await, Packet::PubAck { pkid: 7 });
    assert!(matches!(
        c.next(Duration::from_millis(300)).await,
        Ev::Timeout
    ));
    assert_eq!(m.handle.product()["hmod"], "HEAT");
    assert_eq!(m.handle.commands().len(), 1);
    m.stop().await;
}

#[tokio::test]
async fn ping_and_silence() {
    let m = mock().await;
    let mut c = Client::login(m.addr).await;
    c.send(&Packet::PingReq).await;
    assert_eq!(c.packet().await, Packet::PingResp);
    m.handle.go_silent(true);
    c.send(&Packet::PingReq).await;
    assert!(matches!(
        c.next(Duration::from_millis(300)).await,
        Ev::Timeout
    ));
    m.handle.go_silent(false);
    c.send(&Packet::PingReq).await;
    assert_eq!(c.packet().await, Packet::PingResp);
    m.stop().await;
}

#[tokio::test]
async fn drop_clients_closes_sockets() {
    let m = mock().await;
    let mut c = Client::login(m.addr).await;
    assert_eq!(m.handle.connections(), 1);
    m.handle.drop_clients();
    assert!(matches!(c.next(Duration::from_secs(2)).await, Ev::Closed));
    assert_eq!(m.handle.connections(), 0);
    // It accepts new clients afterwards.
    let _c2 = Client::login(m.addr).await;
    assert_eq!(m.handle.connections(), 1);
    m.stop().await;
}

#[tokio::test]
async fn max_clients_refuses_or_kicks() {
    let m = mock().await;
    m.handle.set_max_clients(Some(1), false);
    let mut first = Client::login(m.addr).await;
    let mut second = Client::open(m.addr).await;
    assert_eq!(
        second
            .connect_with(Protocol::V31, "client2", SERIAL, CRED)
            .await,
        ConnectReturnCode::ServerUnavailable
    );
    // The first is unharmed.
    first.send(&Packet::PingReq).await;
    assert_eq!(first.packet().await, Packet::PingResp);

    m.handle.set_max_clients(Some(1), true);
    let mut third = Client::open(m.addr).await;
    assert_eq!(
        third
            .connect_with(Protocol::V31, "client3", SERIAL, CRED)
            .await,
        ConnectReturnCode::Accepted
    );
    assert!(matches!(
        first.next(Duration::from_secs(2)).await,
        Ev::Closed
    ));
    third.send(&Packet::PingReq).await;
    assert_eq!(third.packet().await, Packet::PingResp);
    assert_eq!(m.handle.connections(), 1);
    m.stop().await;
}

#[tokio::test]
async fn records_commands_and_frees_the_port() {
    let m = mock().await;
    let addr = m.addr;
    let mut c = Client::login(addr).await;
    let a = json!({"msg":"REQUEST-CURRENT-STATE","time":"2026-11-08T14:45:00Z"});
    let b = json!({"msg":"STATE-SET","time":"t","mode-reason":"LAPP","data":{"oson":"ON"}});
    c.command(&a, QoS::AtMostOnce).await;
    c.command(&b, QoS::AtLeastOnce).await;
    assert_eq!(c.packet().await, Packet::PubAck { pkid: 7 });
    assert_eq!(m.handle.commands(), vec![a, b]);

    m.stop().await;
    assert!(matches!(c.next(Duration::from_secs(2)).await, Ev::Closed));
    // The port is free again.
    let again = mock_dyson::start(addr, spec()).await.unwrap();
    again.stop().await;
}

#[test]
fn binary_prints_listening_lines() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mock-dyson"))
        .args([
            "--device",
            "127.0.0.1:0=AB1-US-ABC1234A:secret",
            "--device",
            "127.0.0.1:0=ZZ9-US-XYZ9999Z:other",
            "--apply-delay-ms",
            "10",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().take(2) {
            let _ = tx.send(line.unwrap_or_default());
        }
    });
    let first = rx.recv_timeout(Duration::from_secs(5));
    let second = rx.recv_timeout(Duration::from_secs(5));
    let _ = child.kill();
    let _ = child.wait();
    let first = first.unwrap();
    let second = second.unwrap();
    assert!(
        first.starts_with("LISTENING AB1-US-ABC1234A 127.0.0.1:"),
        "{first}"
    );
    assert!(
        second.starts_with("LISTENING ZZ9-US-XYZ9999Z 127.0.0.1:"),
        "{second}"
    );
    assert_ne!(first.split(' ').nth(2), second.split(' ').nth(2));
}

//! Client tests against a scripted fake broker on a loopback socket (real time, short timeouts).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use lar_mqtt::packet::{Decoder, Packet, Publish};
use lar_mqtt::{ConnectOptions, ConnectReturnCode, MqttError, Password, Protocol, QoS, connect};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(3);

struct Broker {
    stream: TcpStream,
    dec: Decoder,
    queue: VecDeque<Packet>,
}

impl Broker {
    /// The next packet from the client, or `None` at end of stream.
    async fn next(&mut self) -> Option<Packet> {
        loop {
            if let Some(p) = self.queue.pop_front() {
                return Some(p);
            }
            let mut buf = [0u8; 4096];
            let n = timeout(WAIT, self.stream.read(&mut buf))
                .await
                .expect("broker read timed out")
                .expect("broker read failed");
            if n == 0 {
                return None;
            }
            self.queue
                .extend(self.dec.feed(&buf[..n]).expect("bad packet"));
        }
    }

    async fn expect(&mut self) -> Packet {
        self.next().await.expect("client closed the socket")
    }

    async fn send(&mut self, p: Packet) {
        let mut out = Vec::new();
        p.encode(&mut out).expect("encode");
        self.stream.write_all(&out).await.expect("broker write");
    }

    async fn accept_connect(&mut self) -> lar_mqtt::packet::Connect {
        let Packet::Connect(c) = self.expect().await else {
            panic!("expected CONNECT")
        };
        self.send(Packet::ConnAck {
            session_present: false,
            code: ConnectReturnCode::Accepted,
        })
        .await;
        c
    }
}

async fn listener() -> (TcpListener, ConnectOptions) {
    let l = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = l.local_addr().expect("addr").port();
    let mut o = ConnectOptions::new("127.0.0.1", port, "tester");
    o.connect_timeout = Duration::from_millis(300);
    o.ack_timeout = Duration::from_millis(300);
    (l, o)
}

async fn accept(l: &TcpListener) -> Broker {
    let (stream, _) = timeout(WAIT, l.accept())
        .await
        .expect("accept")
        .expect("accept");
    Broker {
        stream,
        dec: Decoder::new(1 << 20),
        queue: VecDeque::new(),
    }
}

/// A connected client and its broker.
async fn pair(
    tweak: impl FnOnce(&mut ConnectOptions),
) -> (lar_mqtt::Client, lar_mqtt::Events, Broker) {
    let (l, mut o) = listener().await;
    tweak(&mut o);
    let client = tokio::spawn(connect(o));
    let mut b = accept(&l).await;
    b.accept_connect().await;
    let (c, e) = client.await.expect("join").expect("connect");
    (c, e, b)
}

#[tokio::test]
async fn connects_with_each_protocol() {
    for (proto, name, level) in [(Protocol::V31, "MQIsdp", 3), (Protocol::V311, "MQTT", 4)] {
        let (l, mut o) = listener().await;
        o.protocol = proto;
        o.username = Some("user".into());
        o.password = Some(Password::new("secret"));
        let client = tokio::spawn(connect(o));
        let mut b = accept(&l).await;
        // Check the raw bytes for the protocol name and level too.
        let mut buf = [0u8; 256];
        let n = timeout(WAIT, b.stream.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let mut raw = vec![0, name.len() as u8];
        raw.extend_from_slice(name.as_bytes());
        raw.push(level);
        assert!(buf[..n].windows(raw.len()).any(|w| w == raw.as_slice()));
        let Packet::Connect(c) = b.dec.feed(&buf[..n]).unwrap().remove(0) else {
            panic!("expected CONNECT")
        };
        assert_eq!(c.protocol, proto);
        assert_eq!(c.client_id, "tester");
        assert!(c.clean_session);
        assert_eq!(c.username.as_deref(), Some("user"));
        assert_eq!(c.password.as_deref(), Some(b"secret".as_slice()));
        b.send(Packet::ConnAck {
            session_present: false,
            code: ConnectReturnCode::Accepted,
        })
        .await;
        client.await.unwrap().expect("connect");
    }
}

#[tokio::test]
async fn refusal_is_reported() {
    let (l, o) = listener().await;
    let client = tokio::spawn(connect(o));
    let mut b = accept(&l).await;
    b.expect().await;
    b.send(Packet::ConnAck {
        session_present: false,
        code: ConnectReturnCode::BadCredentials,
    })
    .await;
    let err = client.await.unwrap().err().expect("must fail");
    assert_eq!(err, MqttError::Refused(ConnectReturnCode::BadCredentials));
}

#[tokio::test]
async fn missing_connack_times_out() {
    let (l, o) = listener().await;
    let started = Instant::now();
    let client = tokio::spawn(connect(o));
    let mut b = accept(&l).await;
    b.expect().await;
    let err = client.await.unwrap().err().expect("must fail");
    assert_eq!(err, MqttError::Timeout("CONNACK"));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn subscribe_returns_granted_or_none() {
    let (client, _events, mut b) = pair(|_| {}).await;
    let sub = tokio::spawn({
        let c = client.clone();
        async move {
            let a = c.subscribe("a/#", QoS::AtLeastOnce).await;
            let r = c.subscribe("bad", QoS::AtLeastOnce).await;
            (a, r)
        }
    });
    for granted in [Some(QoS::AtMostOnce), None] {
        let Packet::Subscribe { pkid, topics } = b.expect().await else {
            panic!("expected SUBSCRIBE")
        };
        assert_eq!(topics.len(), 1);
        b.send(Packet::SubAck {
            pkid,
            granted: vec![granted],
        })
        .await;
    }
    let (a, r) = sub.await.unwrap();
    assert_eq!(a, Ok(Some(QoS::AtMostOnce)));
    assert_eq!(r, Ok(None));
}

#[tokio::test]
async fn publish_qos0_and_qos1() {
    let (client, _events, mut b) = pair(|_| {}).await;
    client
        .publish("t/0", b"zero".to_vec(), QoS::AtMostOnce, true)
        .await
        .unwrap();
    let Packet::Publish(p) = b.expect().await else {
        panic!("expected PUBLISH")
    };
    assert_eq!(
        (p.topic.as_str(), p.payload.as_slice(), p.retain),
        ("t/0", b"zero".as_slice(), true)
    );
    assert_eq!(p.qos, QoS::AtMostOnce);

    let task = tokio::spawn({
        let c = client.clone();
        async move {
            c.publish("t/1", b"one".to_vec(), QoS::AtLeastOnce, false)
                .await
        }
    });
    let Packet::Publish(p) = b.expect().await else {
        panic!("expected PUBLISH")
    };
    let pkid = p.pkid.expect("QoS 1 needs an id");
    assert!(!task.is_finished());
    b.send(Packet::PubAck { pkid }).await;
    assert_eq!(task.await.unwrap(), Ok(()));
}

#[tokio::test]
async fn missing_puback_times_out_and_ends_the_connection() {
    let (client, mut events, mut b) = pair(|_| {}).await;
    let started = Instant::now();
    let r = client
        .publish("t", b"x".to_vec(), QoS::AtLeastOnce, false)
        .await;
    assert_eq!(r, Err(MqttError::Timeout("PUBACK")));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(matches!(b.expect().await, Packet::Publish(_)));
    assert_eq!(events.recv().await, Err(MqttError::Timeout("PUBACK")));
    assert_eq!(events.recv().await, Err(MqttError::Closed));
    assert!(client.is_closed());
}

#[tokio::test]
async fn incoming_qos1_is_acked_and_delivered() {
    let (_client, mut events, mut b) = pair(|_| {}).await;
    b.send(Packet::Publish(Publish {
        dup: false,
        qos: QoS::AtLeastOnce,
        retain: true,
        topic: "in/1".into(),
        pkid: Some(77),
        payload: b"hello".to_vec(),
    }))
    .await;
    assert_eq!(b.expect().await, Packet::PubAck { pkid: 77 });
    let m = timeout(WAIT, events.recv()).await.unwrap().unwrap();
    assert_eq!(m.topic, "in/1");
    assert_eq!(m.payload, b"hello");
    assert_eq!(m.qos, QoS::AtLeastOnce);
    assert!(m.retain);
}

#[tokio::test]
async fn keep_alive_sends_pingreq_and_accepts_pingresp() {
    let (client, _events, mut b) = pair(|o| o.keep_alive = Duration::from_secs(1)).await;
    let started = Instant::now();
    assert_eq!(b.expect().await, Packet::PingReq);
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(800), "{waited:?}");
    assert!(waited < Duration::from_millis(1800), "{waited:?}");
    b.send(Packet::PingResp).await;
    // Answered, so the connection survives past the ack timeout.
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert!(!client.is_closed());
}

#[tokio::test]
async fn unanswered_ping_times_out() {
    let (_client, mut events, mut b) = pair(|o| o.keep_alive = Duration::from_secs(1)).await;
    assert_eq!(b.expect().await, Packet::PingReq);
    assert_eq!(
        timeout(WAIT, events.recv()).await.unwrap(),
        Err(MqttError::Timeout("PINGRESP"))
    );
}

#[tokio::test]
async fn broker_close_ends_events_and_client() {
    let (client, mut events, b) = pair(|_| {}).await;
    drop(b);
    let first = timeout(WAIT, events.recv()).await.unwrap();
    assert!(first.is_err());
    assert_eq!(events.recv().await, Err(MqttError::Closed));
    assert_eq!(
        client.publish("t", vec![], QoS::AtMostOnce, false).await,
        Err(MqttError::Closed)
    );
    assert_eq!(
        client.subscribe("t", QoS::AtMostOnce).await,
        Err(MqttError::Closed)
    );
    assert!(client.is_closed());
}

#[tokio::test]
async fn disconnect_sends_disconnect_then_eof() {
    let (client, _events, mut b) = pair(|_| {}).await;
    client.disconnect().await;
    assert_eq!(b.expect().await, Packet::Disconnect);
    assert!(b.next().await.is_none());
    assert!(client.is_closed());
    client.disconnect().await; // never fails, even when already closed
}

#[tokio::test]
async fn dropping_every_client_disconnects() {
    let (client, events, mut b) = pair(|_| {}).await;
    drop(client);
    assert_eq!(b.expect().await, Packet::Disconnect);
    assert!(b.next().await.is_none());
    drop(events);
}

#[tokio::test]
async fn burst_arrives_in_order() {
    let (_client, mut events, mut b) = pair(|_| {}).await;
    let mut out = Vec::new();
    for i in 0..100u32 {
        Packet::Publish(Publish {
            dup: false,
            qos: QoS::AtMostOnce,
            retain: false,
            topic: "burst".into(),
            pkid: None,
            payload: i.to_be_bytes().to_vec(),
        })
        .encode(&mut out)
        .unwrap();
    }
    b.stream.write_all(&out).await.unwrap();
    for i in 0..100u32 {
        let m = timeout(WAIT, events.recv()).await.unwrap().unwrap();
        assert_eq!(m.payload, i.to_be_bytes());
    }
}

#[tokio::test]
async fn messages_are_dropped_when_events_is_dropped() {
    let (client, events, mut b) = pair(|_| {}).await;
    drop(events);
    b.send(Packet::Publish(Publish {
        dup: false,
        qos: QoS::AtLeastOnce,
        retain: false,
        topic: "x".into(),
        pkid: Some(1),
        payload: vec![],
    }))
    .await;
    assert_eq!(b.expect().await, Packet::PubAck { pkid: 1 });
    assert!(!client.is_closed());
}

#[test]
fn connect_options_debug_hides_the_password() {
    let mut o = ConnectOptions::new("h", 1883, "c");
    o.password = Some(Password::new("hunter2"));
    assert!(!format!("{o:?}").contains("hunter2"));
}

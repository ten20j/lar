//! Tests for the session and the self-test, against `MockReceiver` on localhost with short timings.
//! The `*_live` tests need a real speaker and are `#[ignore]`d; no agent runs them (D93).

use std::sync::Arc;
use std::time::{Duration, Instant};

use lar_airplay::audio::{Clip, Packetizer};
use lar_airplay::conn::ConnTiming;
use lar_airplay::player::{Connector, SessionConnector};
use lar_airplay::session::{Session, SessionConfig, SessionTiming, self_test};
use lar_airplay::{AirPlayError, Command, PlayEnd, PlayOptions, Repeat, SenderIdentity, Target};
use lar_hap::FixedRandom;
use mock_airplay::{Fault, MockConfig, MockEvent, MockReceiver};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

const INITIAL_DB: f32 = -20.0;
/// 66,150 frames of trailing silence, in packets of 352 frames, rounded up.
const PAD_PACKETS: usize = 188;

async fn mock(faults: Vec<Fault>) -> MockReceiver {
    MockReceiver::start(MockConfig {
        name: "Kitchen".into(),
        model: "AudioAccessory5,1".into(),
        initial_volume_db: INITIAL_DB,
        faults,
    })
    .await
    .unwrap()
}

fn timing() -> SessionTiming {
    SessionTiming {
        conn: ConnTiming {
            connect: Duration::from_secs(1),
            response: Duration::from_millis(400),
        },
        feedback_every: Duration::from_millis(150),
        sync_every: Duration::from_millis(200),
        feedback_misses: 3,
        event_connect_tries: 3,
        event_retry: Duration::from_millis(50),
    }
}

fn cfg() -> SessionConfig {
    SessionConfig {
        identity: SenderIdentity::random(&FixedRandom::new(3)),
        rng: Arc::new(FixedRandom::new(9)),
        timing: timing(),
    }
}

fn target(m: &MockReceiver) -> Target {
    Target {
        name: "Kitchen".into(),
        addr: m.addr(),
    }
}

fn opts(volume: Option<f32>) -> PlayOptions {
    PlayOptions {
        volume,
        repeat: Repeat::Once,
        max_duration: None,
    }
}

const WAIT: Duration = Duration::from_secs(2);

/// A play running in the background.
struct Running {
    handle: JoinHandle<Result<PlayEnd, AirPlayError>>,
    commands: mpsc::Sender<Command>,
    started: oneshot::Receiver<()>,
}

async fn start_play(m: &MockReceiver, clip: Clip, opts: PlayOptions) -> Running {
    let session = Session::open(&target(m), &cfg()).await.unwrap();
    let (commands, rx) = mpsc::channel(8);
    let (started_tx, started) = oneshot::channel();
    let handle = tokio::spawn(session.play(clip, opts, rx, started_tx));
    Running {
        handle,
        commands,
        started,
    }
}

fn index(events: &[MockEvent], pred: impl Fn(&MockEvent) -> bool) -> usize {
    events
        .iter()
        .position(pred)
        .unwrap_or_else(|| panic!("event not found in {events:?}"))
}

fn is_audio(e: &MockEvent) -> bool {
    matches!(e, MockEvent::Audio { .. })
}

#[tokio::test]
async fn open_does_both_setups_and_the_event_channel() {
    let m = mock(vec![]).await;
    let session = Session::open(&target(&m), &cfg()).await.unwrap();
    m.wait_for(|e| matches!(e, MockEvent::Setup2 { .. }), WAIT)
        .await
        .unwrap();
    let ev = m.events();
    assert_eq!(ev[0], MockEvent::Connected);
    assert_eq!(ev[1], MockEvent::InfoServed { encrypted: false });
    assert_eq!(ev[2], MockEvent::Paired);
    assert!(matches!(ev[3], MockEvent::Setup1 { timing_port } if timing_port != 0));
    m.wait_for(|e| *e == MockEvent::EventChannelConnected, WAIT)
        .await
        .unwrap();
    let setup2 = index(&m.events(), |e| matches!(e, MockEvent::Setup2 { .. }));
    assert_eq!(
        m.events()[setup2],
        MockEvent::Setup2 {
            ct: 1,
            audio_format: 0x800,
            spf: 352,
            shk_len: 32
        }
    );
    // The event channel works both ways: the speaker's request gets a 200.
    assert_eq!(m.send_event().await.unwrap(), 200);
    assert_eq!(
        session.info().get("model").and_then(|v| v.as_str()),
        Some("AudioAccessory5,1")
    );
}

#[tokio::test]
async fn play_sends_every_packet_and_restores_the_volume() {
    let m = mock(vec![]).await;
    let clip = Clip::tone(440, 300);
    let began = Instant::now();
    let mut run = start_play(&m, clip.clone(), opts(Some(0.5))).await;
    (&mut run.started).await.unwrap();
    // `started` follows the first packet being sent, so the speaker sees audio at once.
    m.wait_for(is_audio, Duration::from_millis(500))
        .await
        .unwrap();
    assert_eq!(run.handle.await.unwrap(), Ok(PlayEnd::Finished));
    assert!(
        began.elapsed() < Duration::from_secs(3),
        "{:?}",
        began.elapsed()
    );

    let packetizer = Packetizer::new(clip, Repeat::Once);
    let clip_packets = usize::try_from(packetizer.packets().unwrap()).unwrap();
    let total = clip_packets + PAD_PACKETS;
    let deadline = Instant::now() + WAIT;
    while m.audio().len() < total && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let audio = m.audio();
    assert_eq!(audio.len(), total);
    let first_seq = audio[0].0;
    for (n, (seq, payload)) in audio.iter().enumerate() {
        assert_eq!(*seq, first_seq.wrapping_add(n as u16));
        match packetizer.payload(n as u64) {
            Some(want) => assert_eq!(payload.as_slice(), want.as_slice(), "packet {n}"),
            None => assert!(payload.iter().all(|b| *b == 0), "padding {n}"),
        }
    }

    let ev = m.events();
    let record = index(&ev, |e| *e == MockEvent::Record);
    let flush = index(&ev, |e| matches!(e, MockEvent::Flush { .. }));
    let vol = index(&ev, |e| *e == MockEvent::Volume(-15.0));
    let first_audio = index(&ev, is_audio);
    assert!(record < flush && flush < vol && vol < first_audio, "{ev:?}");
    // The first FLUSH carries the first packet's sequence number and the 1.5 s latency.
    assert_eq!(
        ev[flush],
        MockEvent::Flush {
            seq: first_seq,
            rtptime: 66_150
        }
    );
    let restore = index(&ev, |e| *e == MockEvent::Volume(INITIAL_DB));
    assert!(restore > first_audio);
    assert_eq!(ev.last(), Some(&MockEvent::Teardown), "{ev:?}");
    assert!(!ev.contains(&MockEvent::BadAudio));
}

#[tokio::test]
async fn stop_flushes_restores_and_tears_down_quickly() {
    let m = mock(vec![]).await;
    let mut run = start_play(&m, Clip::tone(440, 5000), opts(Some(0.5))).await;
    (&mut run.started).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = m.events().len();
    let asked = Instant::now();
    run.commands.send(Command::Stop).await.unwrap();
    assert_eq!(run.handle.await.unwrap(), Ok(PlayEnd::Stopped));
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );
    let tail: Vec<MockEvent> = m
        .events()
        .into_iter()
        .skip(before)
        .filter(|e| !is_audio(e) && !matches!(e, MockEvent::Feedback | MockEvent::Sync { .. }))
        .filter(|e| !matches!(e, MockEvent::TimingReply))
        .collect();
    assert!(
        matches!(
            tail.as_slice(),
            [MockEvent::Flush { .. }, MockEvent::Volume(v), MockEvent::Teardown] if *v == INITIAL_DB
        ),
        "{tail:?}"
    );
}

#[tokio::test]
async fn set_volume_while_playing_reaches_the_speaker() {
    let m = mock(vec![]).await;
    let mut run = start_play(&m, Clip::tone(440, 5000), opts(Some(0.5))).await;
    (&mut run.started).await.unwrap();
    run.commands.send(Command::SetVolume(0.0)).await.unwrap();
    m.wait_for(|e| *e == MockEvent::Volume(-144.0), WAIT)
        .await
        .unwrap();
    run.commands.send(Command::Stop).await.unwrap();
    assert_eq!(run.handle.await.unwrap(), Ok(PlayEnd::Stopped));
}

#[tokio::test]
async fn sync_packets_come_every_sync_every_and_the_first_is_marked() {
    let m = mock(vec![]).await;
    let mut run = start_play(&m, Clip::tone(440, 5000), opts(None)).await;
    (&mut run.started).await.unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await;
    run.commands.send(Command::Stop).await.unwrap();
    run.handle.await.unwrap().unwrap();
    let syncs: Vec<bool> = m
        .events()
        .iter()
        .filter_map(|e| match e {
            MockEvent::Sync { first, .. } => Some(*first),
            _ => None,
        })
        .collect();
    // 200 ms apart over ~0.9 s: the one at once and about four more.
    assert!((4..=7).contains(&syncs.len()), "{syncs:?}");
    assert!(syncs[0]);
    assert!(syncs[1..].iter().all(|f| !f));
}

#[tokio::test]
async fn feedback_comes_every_feedback_every() {
    let m = mock(vec![]).await;
    let mut run = start_play(&m, Clip::tone(440, 5000), opts(None)).await;
    (&mut run.started).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    run.commands.send(Command::Stop).await.unwrap();
    run.handle.await.unwrap().unwrap();
    let n = m
        .events()
        .iter()
        .filter(|e| **e == MockEvent::Feedback)
        .count();
    // 150 ms apart over ~1 s.
    assert!((5..=8).contains(&n), "{n} feedbacks");
}

#[tokio::test]
async fn timing_requests_and_retransmit_requests_are_answered() {
    let m = mock(vec![]).await;
    let mut run = start_play(&m, Clip::tone(440, 5000), opts(None)).await;
    (&mut run.started).await.unwrap();
    m.send_timing_request().await.unwrap();
    m.wait_for(|e| *e == MockEvent::TimingReply, WAIT)
        .await
        .unwrap();
    // Ask again for a packet that went out a moment ago.
    let deadline = Instant::now() + WAIT;
    while m.audio().len() < 5 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let seq = m.audio()[2].0;
    m.request_retransmit(seq, 1).await.unwrap();
    m.wait_for(|e| *e == MockEvent::RetransmitReply { seq }, WAIT)
        .await
        .unwrap();
    run.commands.send(Command::Stop).await.unwrap();
    run.handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn busy_on_setup_fails_open_with_busy() {
    let m = mock(vec![Fault::BusyOnSetup(1)]).await;
    let err = Session::open(&target(&m), &cfg()).await.err();
    assert_eq!(err, Some(AirPlayError::Busy));
}

#[tokio::test]
async fn refused_pairing_fails_open_with_pairing_refused() {
    let m = mock(vec![Fault::RefusePairing(2)]).await;
    let err = Session::open(&target(&m), &cfg()).await.err();
    assert!(
        matches!(err, Some(AirPlayError::PairingRefused(_))),
        "{err:?}"
    );
    assert!(!m.events().contains(&MockEvent::Paired));
}

#[tokio::test]
async fn a_dropped_connection_ends_the_play_with_closed() {
    let m = mock(vec![Fault::DropAfterPackets(20)]).await;
    let run = start_play(&m, Clip::tone(440, 5000), opts(None)).await;
    let end = tokio::time::timeout(Duration::from_secs(3), run.handle)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(end, Err(AirPlayError::Closed));
    assert!(m.events().contains(&MockEvent::Dropped));
}

#[tokio::test]
async fn silent_feedback_ends_the_play_with_a_timeout() {
    let m = mock(vec![Fault::SilentFeedback]).await;
    let run = start_play(&m, Clip::tone(440, 5000), opts(None)).await;
    let end = tokio::time::timeout(Duration::from_secs(3), run.handle)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(end, Err(AirPlayError::Timeout("feedback".into())));
    // It still said goodbye.
    m.wait_for(|e| *e == MockEvent::Teardown, WAIT)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_missing_event_channel_fails_open_after_the_tries() {
    let m = mock(vec![Fault::NoEventChannel]).await;
    let began = Instant::now();
    let err = Session::open(&target(&m), &cfg()).await.err();
    assert!(matches!(err, Some(AirPlayError::Unreachable(_))), "{err:?}");
    // Three tries with 50 ms between them.
    assert!(began.elapsed() >= Duration::from_millis(100));
    assert!(!m.events().contains(&MockEvent::EventChannelConnected));
    assert!(
        !m.events()
            .iter()
            .any(|e| matches!(e, MockEvent::Setup2 { .. }))
    );
}

#[tokio::test]
async fn light_self_test_pairs_and_makes_no_setup() {
    let m = mock(vec![]).await;
    let report = self_test(&target(&m), &cfg(), false).await.unwrap();
    assert_eq!(report.name, "Kitchen");
    assert_eq!(report.model.as_deref(), Some("AudioAccessory5,1"));
    assert_eq!(report.source_version.as_deref(), Some("1005.13.2"));
    assert_eq!(report.stream_ms, None);
    let ev = m.events();
    assert!(ev.contains(&MockEvent::Paired));
    assert!(ev.contains(&MockEvent::InfoServed { encrypted: true }));
    assert!(!ev.iter().any(|e| matches!(e, MockEvent::Setup1 { .. })));
    assert!(!ev.iter().any(is_audio));
}

#[tokio::test]
async fn deep_self_test_plays_a_second_of_muted_silence() {
    let m = mock(vec![]).await;
    let report = self_test(&target(&m), &cfg(), true).await.unwrap();
    assert!(report.stream_ms.is_some());
    assert_eq!(report.model.as_deref(), Some("AudioAccessory5,1"));
    let ev = m.events();
    let setup1 = index(&ev, |e| matches!(e, MockEvent::Setup1 { .. }));
    let setup2 = index(&ev, |e| matches!(e, MockEvent::Setup2 { .. }));
    let record = index(&ev, |e| *e == MockEvent::Record);
    let mute = index(&ev, |e| *e == MockEvent::Volume(-144.0));
    assert!(
        setup1 < setup2 && setup2 < record && record < mute,
        "{ev:?}"
    );
    assert_eq!(ev.last(), Some(&MockEvent::Teardown));
    // 1 s of clip is 126 packets.
    let deadline = Instant::now() + WAIT;
    while m.audio().len() < 126 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(m.audio().len() >= 126);
}

#[tokio::test]
async fn dropping_a_playing_future_closes_the_connection() {
    let m = mock(vec![]).await;
    let mut run = start_play(&m, Clip::tone(440, 5000), opts(None)).await;
    (&mut run.started).await.unwrap();
    assert_eq!(m.send_event().await.unwrap(), 200);
    run.handle.abort();
    assert!(run.handle.await.unwrap_err().is_cancelled());
    // The mock's TCP connection ended, which takes its event channel with it.
    let deadline = Instant::now() + WAIT;
    loop {
        if m.send_event().await.is_err() {
            break;
        }
        assert!(Instant::now() < deadline, "the connection stayed open");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn session_connector_plays_through_to_finished() {
    let m = mock(vec![]).await;
    let connector = SessionConnector { cfg: cfg() };
    let (_commands, rx) = mpsc::channel(1);
    let (started_tx, started_rx) = oneshot::channel();
    let end = connector
        .play(
            target(&m),
            Clip::tone(440, 100),
            opts(Some(0.2)),
            rx,
            started_tx,
        )
        .await;
    assert_eq!(end, Ok(PlayEnd::Finished));
    assert!(started_rx.await.is_ok());
    assert_eq!(m.events().last(), Some(&MockEvent::Teardown));
}

/// The target named by AIRPLAY_HOST: a name, an IP or host:port (port 7000 when absent).
async fn live_target() -> Target {
    let host = std::env::var("AIRPLAY_HOST").expect("set AIRPLAY_HOST");
    let with_port = if host.contains(':') {
        host.clone()
    } else {
        format!("{host}:7000")
    };
    let addr = tokio::net::lookup_host(with_port)
        .await
        .unwrap()
        .find(std::net::SocketAddr::is_ipv4)
        .expect("no IPv4 address");
    Target { name: host, addr }
}

fn live_cfg() -> SessionConfig {
    SessionConfig {
        identity: SenderIdentity::random(&lar_airplay::SystemRandom),
        rng: Arc::new(lar_airplay::SystemRandom),
        timing: SessionTiming::default(),
    }
}

/// MAKES SOUND: plays a 2 s 440 Hz tone at volume 0.15 on the speaker named by AIRPLAY_HOST.
/// For the L1 card only; no agent runs it (D93).
#[tokio::test]
#[ignore = "needs a real speaker and makes sound"]
async fn play_tone_live() {
    let session = Session::open(&live_target().await, &live_cfg())
        .await
        .unwrap();
    let (_commands, rx) = mpsc::channel(1);
    let (started, _) = oneshot::channel();
    let end = session
        .play(Clip::tone(440, 2000), opts(Some(0.15)), rx, started)
        .await;
    assert_eq!(end, Ok(PlayEnd::Finished));
}

/// Silent: the light self-test (connect, /info, pair, encrypted /info) against AIRPLAY_HOST.
#[tokio::test]
#[ignore = "needs a real speaker"]
async fn self_test_live() {
    let report = self_test(&live_target().await, &live_cfg(), false)
        .await
        .unwrap();
    println!("{report:?}");
    assert!(report.pair_ms > 0 || report.connect_ms > 0 || report.model.is_some());
}

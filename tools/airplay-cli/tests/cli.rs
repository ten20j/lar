//! The CLI binary against `MockReceiver`s on 127.0.0.1 and a fake mDNS responder on 127.0.0.1.
//! Nothing here touches the network or makes a sound.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use lar_airplay::Repeat;
use lar_airplay::audio::{Clip, Packetizer};
use lar_airplay::consts::{FRAMES_PER_PACKET, LATENCY_FRAMES};
use mock_airplay::{Fault, MockConfig, MockEvent, MockReceiver};
use tokio::net::UdpSocket;

const BIN: &str = env!("CARGO_BIN_EXE_airplay-cli");

fn airplay_fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/lar-airplay/tests/fixtures")
        .join(rel)
}

async fn mock(name: &str, faults: Vec<Fault>) -> MockReceiver {
    MockReceiver::start(MockConfig {
        name: name.to_string(),
        model: "AudioAccessory5,1".to_string(),
        initial_volume_db: -20.0,
        faults,
    })
    .await
    .expect("the mock starts")
}

fn command(args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args).stdin(Stdio::null());
    cmd
}

/// Runs the CLI to its end without blocking the runtime that the mocks live on.
async fn run(mut cmd: Command) -> Output {
    tokio::task::spawn_blocking(move || cmd.output().expect("the binary runs"))
        .await
        .expect("the wait finishes")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn audio_count(m: &MockReceiver) -> usize {
    m.events()
        .iter()
        .filter(|e| matches!(e, MockEvent::Audio { .. }))
        .count()
}

fn has(m: &MockReceiver, want: &MockEvent) -> bool {
    m.events().iter().any(|e| e == want)
}

/// Packets of trailing silence after a clip (§2.2 step 11).
fn silence_packets() -> usize {
    (LATENCY_FRAMES as usize).div_ceil(FRAMES_PER_PACKET as usize)
}

/// A fake mDNS responder: it answers every question with the two recorded HomePod replies.
async fn responder(answers: bool) -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let replies = [
        std::fs::read(airplay_fixture("mdns/kitchen.bin")).unwrap(),
        std::fs::read(airplay_fixture("mdns/living_room.bin")).unwrap(),
    ];
    tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        while let Ok((_, from)) = socket.recv_from(&mut buf).await {
            if answers {
                for r in &replies {
                    let _ = socket.send_to(r, from).await;
                }
            }
        }
    });
    addr
}

#[tokio::test]
async fn info_shows_the_model_and_pairing() {
    let m = mock("Mock", vec![]).await;
    let out = run(command(&["info", &m.addr().to_string()])).await;
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("AudioAccessory5,1"), "{said}");
    assert!(said.contains("pairing: ok"), "{said}");
    assert!(said.contains("AirPlay 2: yes"), "{said}");
    assert!(said.contains("encrypted /info"), "{said}");
    assert!(has(&m, &MockEvent::Paired));
    m.close().await;
}

#[tokio::test]
async fn the_light_test_succeeds() {
    let m = mock("Mock", vec![]).await;
    let out = run(command(&["test", &m.addr().to_string()])).await;
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("ok"), "{}", text(&out));
    assert_eq!(audio_count(&m), 0, "a light test streams nothing");
    m.close().await;
}

#[tokio::test]
async fn the_deep_test_streams_silence() {
    let m = mock("Mock", vec![]).await;
    let out = run(command(&["test", "--deep", &m.addr().to_string()])).await;
    assert!(out.status.success(), "{}", text(&out));
    assert!(audio_count(&m) > 0);
    assert!(has(&m, &MockEvent::Teardown));
    m.close().await;
}

#[tokio::test]
async fn a_refused_pairing_fails_and_names_the_home_app_setting() {
    let m = mock("Mock", vec![Fault::RefusePairing(2)]).await;
    let out = run(command(&["test", &m.addr().to_string()])).await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(
        text(&out).contains("Allow Speaker & TV Access"),
        "{}",
        text(&out)
    );
    m.close().await;
}

#[tokio::test]
async fn a_tone_reaches_two_speakers() {
    let (a, b) = (mock("One", vec![]).await, mock("Two", vec![]).await);
    let (addr_a, addr_b) = (a.addr().to_string(), b.addr().to_string());
    let out = run(command(&[
        "tone",
        &addr_a,
        &addr_b,
        "--seconds",
        "1",
        "--volume",
        "0.2",
    ]))
    .await;
    assert!(out.status.success(), "{}", text(&out));
    for m in [&a, &b] {
        assert!(audio_count(m) > 0);
        assert!(has(m, &MockEvent::Volume(-24.0)));
        assert!(has(m, &MockEvent::Teardown));
    }
    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn play_sends_the_clip_twice_and_the_latency_padding() {
    let wav = airplay_fixture("wav/stereo.wav");
    let clip = Clip::load(&wav).unwrap();
    let clip_packets = Packetizer::new(clip, Repeat::Times(2)).packets().unwrap() as usize;
    let m = mock("Mock", vec![]).await;
    let addr = m.addr().to_string();
    let out = run(command(&[
        "play",
        &addr,
        "--file",
        wav.to_str().unwrap(),
        "--repeat",
        "2",
    ]))
    .await;
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(audio_count(&m), clip_packets + silence_packets());
    assert!(
        !m.events().iter().any(|e| matches!(e, MockEvent::BadAudio)),
        "the mock rejected a packet"
    );
    m.close().await;
}

#[tokio::test]
async fn ctrl_c_ends_a_play_forever_cleanly() {
    let (a, b) = (mock("One", vec![]).await, mock("Two", vec![]).await);
    let wav = airplay_fixture("wav/stereo.wav");
    let mut cmd = command(&[
        "play",
        &a.addr().to_string(),
        &b.addr().to_string(),
        "--file",
        wav.to_str().unwrap(),
        "--repeat",
        "forever",
        "--volume",
        "0.1",
    ]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = cmd.spawn().expect("the binary starts");
    let pid = child.id().to_string();
    let waiting = tokio::task::spawn_blocking(move || child.wait_with_output().expect("waits"));
    for m in [&a, &b] {
        m.wait_for(
            |e| matches!(e, MockEvent::Audio { .. }),
            Duration::from_secs(10),
        )
        .await
        .expect("audio starts");
    }
    let sent = Command::new("/bin/kill")
        .args(["-INT", &pid])
        .status()
        .expect("kill runs");
    assert!(sent.success());
    for m in [&a, &b] {
        m.wait_for(|e| *e == MockEvent::Teardown, Duration::from_secs(2))
            .await
            .expect("teardown within 2 s");
    }
    let out = tokio::time::timeout(Duration::from_secs(3), waiting)
        .await
        .expect("the CLI exits")
        .expect("joined");
    assert!(out.status.success(), "{}", text(&out));
    a.close().await;
    b.close().await;
}

/// Needs the `lar_airplay::tap` trace events of the contract change request in the card report.
#[tokio::test]
#[ignore = "needs the lar_airplay::tap events (contract change request from card CL)"]
async fn capture_records_every_method_and_hides_the_key() {
    let m = mock("Mock", vec![]).await;
    let file = std::env::temp_dir().join(format!("airplay-cli-capture-{}.txt", std::process::id()));
    let out = run(command(&[
        "--capture",
        file.to_str().unwrap(),
        "tone",
        &m.addr().to_string(),
        "--seconds",
        "1",
        "--volume",
        "0.2",
    ]))
    .await;
    assert!(out.status.success(), "{}", text(&out));
    let captured = std::fs::read_to_string(&file).expect("the capture exists");
    let _ = std::fs::remove_file(&file);
    for method in [
        "> GET /info",
        "> POST /pair-setup",
        "> SETUP ",
        "> RECORD ",
        "> FLUSH ",
        "> SET_PARAMETER ",
        "> TEARDOWN ",
    ] {
        assert!(
            captured.contains(method),
            "{method} missing from:\n{captured}"
        );
    }
    assert!(captured.contains("shk = <32 bytes>"), "{captured}");
    assert!(captured.contains("udp audio"), "{captured}");
    // No run of 64 hex digits (a 32-byte key written out) anywhere.
    let mut run_len = 0;
    for c in captured.chars() {
        run_len = if c.is_ascii_hexdigit() {
            run_len + 1
        } else {
            0
        };
        assert!(run_len < 64, "a key-sized hex run is in the capture");
    }
    m.close().await;
}

#[tokio::test]
async fn discover_lists_two_speakers() {
    let dest = responder(true).await;
    let out = run(command(&[
        "discover",
        "--mdns-dest",
        &dest.to_string(),
        "--timeout",
        "1s",
    ]))
    .await;
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("Kitchen"), "{said}");
    assert!(said.contains("Living Room"), "{said}");
    assert!(said.contains("AudioAccessory1,1"), "{said}");
    assert!(said.contains("usable"), "{said}");
    // The header line and two speakers.
    assert_eq!(said.lines().count(), 3, "{said}");
}

#[tokio::test]
async fn discover_with_nobody_answering_says_so() {
    let dest = responder(false).await;
    let out = run(command(&[
        "discover",
        "--mdns-dest",
        &dest.to_string(),
        "--timeout",
        "500ms",
    ]))
    .await;
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("no speakers found"), "{}", text(&out));
}

#[tokio::test]
async fn an_unknown_name_lists_the_names_found() {
    let dest = responder(true).await;
    let mut cmd = command(&["tone", "Garage"]);
    cmd.env("AIRPLAY_CLI_MDNS_DEST", dest.to_string())
        .env("AIRPLAY_CLI_LOOKUP_MS", "800");
    let out = run(cmd).await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let said = text(&out);
    assert!(said.contains("Kitchen"), "{said}");
    assert!(said.contains("Living Room"), "{said}");
}

#[tokio::test]
async fn a_22050_hz_file_prints_the_conversion_command() {
    let wav = airplay_fixture("wav/rate22050.wav");
    let out = run(command(&[
        "play",
        "127.0.0.1:9",
        "--file",
        wav.to_str().unwrap(),
    ]))
    .await;
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("afconvert"), "{}", text(&out));
}

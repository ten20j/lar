//! Proves that `lar-airplay`'s integration tests can use `mock-airplay`, which itself depends on
//! `lar-airplay`. Cargo allows this cycle for dev-dependencies of integration tests.

use std::time::Duration;

use mock_airplay::{MockConfig, MockReceiver};

#[tokio::test]
#[ignore = "until card MK"]
async fn the_mock_starts_inside_an_airplay_test() {
    let mock = MockReceiver::start(MockConfig {
        name: "Test".into(),
        model: "AudioAccessory5,1".into(),
        initial_volume_db: -20.0,
        faults: vec![],
    })
    .await
    .unwrap();
    assert!(mock.addr().ip().is_loopback());
    mock.close().await;
    // The type from lar-airplay is usable in the same test crate.
    assert_eq!(lar_airplay::consts::DEFAULT_PORT, 7000);
    let _ = Duration::ZERO;
}

#[test]
fn both_crates_link_into_one_test() {
    // This compiles only if the cycle works; it runs without touching a todo!().
    assert_eq!(lar_airplay::consts::SAMPLE_RATE, 44_100);
    let config = MockConfig {
        name: "Test".into(),
        model: "AudioAccessory5,1".into(),
        initial_volume_db: -20.0,
        faults: vec![mock_airplay::Fault::SilentFeedback],
    };
    assert_eq!(config.faults.len(), 1);
}

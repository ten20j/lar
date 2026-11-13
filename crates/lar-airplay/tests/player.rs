//! Tests of `Player` over `FakeConnector`, in paused time. No network, no sound.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lar_airplay::audio::Clip;
use lar_airplay::player::{Connector, Player, PlayerEvent};
use lar_airplay::testing::{FakeConnector, FakeEnd, FakeStep};
use lar_airplay::{AirPlayError, Command, PlayEnd, PlayOptions, Repeat, Target};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::Instant;

fn target(name: &str) -> Target {
    Target {
        name: name.to_string(),
        addr: "127.0.0.1:7000".parse().unwrap(),
    }
}

fn opts(repeat: Repeat, max: Option<u64>) -> PlayOptions {
    PlayOptions {
        volume: None,
        repeat,
        max_duration: max.map(Duration::from_secs),
    }
}

fn clip() -> Clip {
    Clip::silence(100)
}

fn setup() -> (Arc<FakeConnector>, Player, broadcast::Receiver<PlayerEvent>) {
    let fake = Arc::new(FakeConnector::new());
    let player = Player::new(fake.clone());
    let events = player.subscribe();
    (fake, player, events)
}

fn drain(rx: &mut broadcast::Receiver<PlayerEvent>) -> Vec<PlayerEvent> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        out.push(e);
    }
    out
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

const START: FakeStep = FakeStep::Start {
    then: FakeEnd::UntilStop,
};

/// Starts after `delay`, to show that targets start side by side.
struct SlowStart {
    delay: Duration,
}

#[async_trait]
impl Connector for SlowStart {
    async fn play(
        &self,
        _target: Target,
        _clip: Clip,
        _opts: PlayOptions,
        mut commands: mpsc::Receiver<Command>,
        started: oneshot::Sender<()>,
    ) -> Result<PlayEnd, AirPlayError> {
        tokio::time::sleep(self.delay).await;
        let _ = started.send(());
        while let Some(cmd) = commands.recv().await {
            if cmd == Command::Stop {
                return Ok(PlayEnd::Stopped);
            }
        }
        Err(AirPlayError::Closed)
    }
}

/// Never starts and never answers.
struct NeverStarts;

#[async_trait]
impl Connector for NeverStarts {
    async fn play(
        &self,
        _target: Target,
        _clip: Clip,
        _opts: PlayOptions,
        _commands: mpsc::Receiver<Command>,
        _started: oneshot::Sender<()>,
    ) -> Result<PlayEnd, AirPlayError> {
        std::future::pending().await
    }
}

#[tokio::test(start_paused = true)]
async fn two_targets_start_at_the_same_instant() {
    let player = Player::new(Arc::new(SlowStart { delay: secs(1) }));
    let mut events = player.subscribe();
    let t0 = Instant::now();
    let report = player
        .play(
            vec![target("a"), target("b")],
            clip(),
            opts(Repeat::Once, None),
        )
        .await;
    assert_eq!(report.started, vec!["a".to_string(), "b".to_string()]);
    assert!(report.failed.is_empty());
    // Side by side: one delay, not two.
    assert_eq!(t0.elapsed(), secs(1));
    let started = drain(&mut events)
        .into_iter()
        .filter(|e| matches!(e, PlayerEvent::Started { .. }))
        .count();
    assert_eq!(started, 2);
    assert_eq!(player.playing(), vec!["a".to_string(), "b".to_string()]);
}

#[tokio::test(start_paused = true)]
async fn busy_twice_then_fine() {
    let (fake, player, mut events) = setup();
    fake.script(
        "a",
        vec![
            FakeStep::FailBeforeStart(AirPlayError::Busy),
            FakeStep::FailBeforeStart(AirPlayError::Busy),
            START,
        ],
    );
    let t0 = Instant::now();
    let report = player
        .play(vec![target("a")], clip(), opts(Repeat::Once, None))
        .await;
    assert_eq!(report.started, vec!["a".to_string()]);
    assert_eq!(t0.elapsed(), secs(2));
    assert_eq!(fake.calls("a"), 3);
    let retries: Vec<_> = drain(&mut events)
        .into_iter()
        .filter_map(|e| match e {
            PlayerEvent::Retrying {
                attempt,
                wait,
                error,
                ..
            } => Some((attempt, wait, error)),
            _ => None,
        })
        .collect();
    assert_eq!(
        retries,
        vec![
            (1, secs(1), AirPlayError::Busy),
            (2, secs(1), AirPlayError::Busy)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn busy_three_times_fails() {
    let (fake, player, _events) = setup();
    fake.script("a", vec![FakeStep::FailBeforeStart(AirPlayError::Busy)]);
    let report = player
        .play(vec![target("a")], clip(), opts(Repeat::Once, None))
        .await;
    assert!(report.started.is_empty());
    assert_eq!(report.failed, vec![("a".to_string(), AirPlayError::Busy)]);
    assert_eq!(fake.calls("a"), 3);
    assert!(player.playing().is_empty());
}

#[tokio::test(start_paused = true)]
async fn unreachable_fails_at_once() {
    let (fake, player, _events) = setup();
    let err = AirPlayError::Unreachable("a".to_string());
    fake.script("a", vec![FakeStep::FailBeforeStart(err.clone())]);
    let t0 = Instant::now();
    let report = player
        .play(vec![target("a")], clip(), opts(Repeat::Once, None))
        .await;
    assert_eq!(report.failed, vec![("a".to_string(), err)]);
    assert_eq!(t0.elapsed(), Duration::ZERO);
    assert_eq!(fake.calls("a"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_target_that_never_starts_times_out() {
    let player = Player::new(Arc::new(NeverStarts));
    let t0 = Instant::now();
    let report = player
        .play(vec![target("a")], clip(), opts(Repeat::Once, None))
        .await;
    assert_eq!(
        report.failed,
        vec![("a".to_string(), AirPlayError::Timeout("start".to_string()))]
    );
    assert_eq!(t0.elapsed(), secs(10));
    assert!(player.playing().is_empty());
    // A new play is not held back by the dead one.
    tokio::time::sleep(secs(3)).await;
    assert!(player.playing().is_empty());
}

#[tokio::test(start_paused = true)]
async fn once_ends_with_finished() {
    let (fake, player, mut events) = setup();
    fake.script(
        "a",
        vec![FakeStep::Start {
            then: FakeEnd::After(secs(5), Ok(PlayEnd::Finished)),
        }],
    );
    let report = player
        .play(vec![target("a")], clip(), opts(Repeat::Once, None))
        .await;
    assert_eq!(report.started, vec!["a".to_string()]);
    assert_eq!(player.playing(), vec!["a".to_string()]);
    tokio::time::sleep(secs(6)).await;
    assert!(player.playing().is_empty());
    let events = drain(&mut events);
    assert_eq!(
        events.last(),
        Some(&PlayerEvent::Ended {
            name: "a".to_string(),
            end: Ok(PlayEnd::Finished)
        })
    );
    assert_eq!(fake.calls("a"), 1);
}

#[tokio::test(start_paused = true)]
async fn forever_reconnects_with_growing_waits() {
    let (fake, player, mut events) = setup();
    fake.script(
        "a",
        vec![FakeStep::Start {
            then: FakeEnd::After(Duration::ZERO, Err(AirPlayError::Closed)),
        }],
    );
    let report = player
        .play(vec![target("a")], clip(), opts(Repeat::Forever, None))
        .await;
    assert_eq!(report.started, vec!["a".to_string()]);
    // 1 + 2 + 4 + 8 + 16 + 30 + 30 = 91 s for seven reconnects.
    tokio::time::sleep(secs(92)).await;
    assert_eq!(fake.calls("a"), 8);
    let waits: Vec<Duration> = drain(&mut events)
        .into_iter()
        .filter_map(|e| match e {
            PlayerEvent::Retrying { wait, .. } => Some(wait),
            _ => None,
        })
        .collect();
    assert_eq!(
        &waits[..7],
        &[
            secs(1),
            secs(2),
            secs(4),
            secs(8),
            secs(16),
            secs(30),
            secs(30)
        ]
    );
    player.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_long_session_resets_the_reconnect_wait() {
    let (fake, player, mut events) = setup();
    fake.script(
        "a",
        vec![
            FakeStep::Start {
                then: FakeEnd::After(Duration::ZERO, Err(AirPlayError::Closed)),
            },
            FakeStep::Start {
                then: FakeEnd::After(Duration::ZERO, Err(AirPlayError::Closed)),
            },
            FakeStep::Start {
                then: FakeEnd::After(secs(61), Err(AirPlayError::Closed)),
            },
            START,
        ],
    );
    player
        .play(vec![target("a")], clip(), opts(Repeat::Forever, None))
        .await;
    tokio::time::sleep(secs(1 + 2 + 61 + 2)).await;
    let waits: Vec<Duration> = drain(&mut events)
        .into_iter()
        .filter_map(|e| match e {
            PlayerEvent::Retrying { wait, .. } => Some(wait),
            _ => None,
        })
        .collect();
    // The third wait would be 4 s, but the session before it played for 61 s.
    assert_eq!(waits, vec![secs(1), secs(2), secs(1)]);
    player.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn max_duration_stops_a_forever_play() {
    let (fake, player, mut events) = setup();
    fake.script("a", vec![START]);
    let t0 = Instant::now();
    player
        .play(vec![target("a")], clip(), opts(Repeat::Forever, Some(60)))
        .await;
    tokio::time::sleep(secs(59)).await;
    assert!(fake.commands("a").is_empty());
    tokio::time::sleep(secs(2)).await;
    assert_eq!(fake.commands("a"), vec![Command::Stop]);
    assert!(player.playing().is_empty());
    assert!(t0.elapsed() >= secs(60));
    let events = drain(&mut events);
    assert_eq!(
        events.last(),
        Some(&PlayerEvent::Ended {
            name: "a".to_string(),
            end: Ok(PlayEnd::TimedOut)
        })
    );
}

#[tokio::test(start_paused = true)]
async fn stop_names_only_those_and_stop_all() {
    let (fake, player, _events) = setup();
    fake.script("a", vec![START]);
    fake.script("b", vec![START]);
    player
        .play(
            vec![target("a"), target("b")],
            clip(),
            opts(Repeat::Forever, None),
        )
        .await;
    let t0 = Instant::now();
    let stopped = player.stop(&["a".to_string()]).await;
    assert_eq!(stopped, vec!["a".to_string()]);
    assert!(t0.elapsed() <= secs(2));
    assert_eq!(player.playing(), vec!["b".to_string()]);
    assert_eq!(fake.commands("a"), vec![Command::Stop]);
    assert!(fake.commands("b").is_empty());

    let stopped = player.stop(&[]).await;
    assert_eq!(stopped, vec!["b".to_string()]);
    assert!(player.playing().is_empty());
    assert_eq!(fake.commands("b"), vec![Command::Stop]);
    // Nothing playing: nothing to report.
    assert!(player.stop(&[]).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_connector_that_ignores_stop_is_aborted_after_two_seconds() {
    let (fake, player, mut events) = setup();
    fake.script(
        "a",
        vec![FakeStep::Start {
            then: FakeEnd::IgnoreStop,
        }],
    );
    player
        .play(vec![target("a")], clip(), opts(Repeat::Forever, None))
        .await;
    let t0 = Instant::now();
    let stopped = player.stop(&[]).await;
    assert_eq!(stopped, vec!["a".to_string()]);
    assert_eq!(t0.elapsed(), secs(2));
    assert!(player.playing().is_empty());
    assert!(drain(&mut events).contains(&PlayerEvent::Ended {
        name: "a".to_string(),
        end: Err(AirPlayError::Timeout("stop".to_string()))
    }));
}

#[tokio::test(start_paused = true)]
async fn a_new_play_stops_the_old_one_first() {
    let (fake, player, _events) = setup();
    fake.script("a", vec![START]);
    player
        .play(vec![target("a")], clip(), opts(Repeat::Forever, None))
        .await;
    assert_eq!(fake.calls("a"), 1);
    let report = player
        .play(vec![target("a")], clip(), opts(Repeat::Forever, None))
        .await;
    assert_eq!(report.started, vec!["a".to_string()]);
    // The first play got its Stop, and the second began after it.
    assert_eq!(fake.commands("a"), vec![Command::Stop]);
    assert_eq!(fake.calls("a"), 2);
    assert_eq!(player.playing(), vec!["a".to_string()]);
    player.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn set_volume_reaches_a_playing_target_only() {
    let (fake, player, _events) = setup();
    fake.script("a", vec![START]);
    player
        .play(vec![target("a")], clip(), opts(Repeat::Forever, None))
        .await;
    assert!(player.set_volume("a", 0.4).await);
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(fake.commands("a"), vec![Command::SetVolume(0.4)]);
    assert!(!player.set_volume("idle", 0.4).await);
    player.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_stops_everything_and_refuses_new_plays() {
    let (fake, player, _events) = setup();
    fake.script("a", vec![START]);
    fake.script("b", vec![START]);
    player
        .play(
            vec![target("a"), target("b")],
            clip(),
            opts(Repeat::Forever, None),
        )
        .await;
    player.shutdown().await;
    assert!(player.playing().is_empty());
    assert_eq!(fake.commands("a"), vec![Command::Stop]);
    assert_eq!(fake.commands("b"), vec![Command::Stop]);
    let report = player
        .play(
            vec![target("a"), target("b")],
            clip(),
            opts(Repeat::Once, None),
        )
        .await;
    assert!(report.started.is_empty());
    assert_eq!(
        report.failed,
        vec![
            ("a".to_string(), AirPlayError::ShuttingDown),
            ("b".to_string(), AirPlayError::ShuttingDown)
        ]
    );
    assert_eq!(fake.calls("a"), 1);
}

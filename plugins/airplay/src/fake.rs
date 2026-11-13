//! A scripted `Speakers` for the plugin's tests: no network, no sound.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use lar_airplay::audio::{Clip, ClipError};
use lar_airplay::discovery::SpeakerInfo;
use lar_airplay::player::{PlayReport, PlayerEvent};
use lar_airplay::session::SelfTestReport;
use lar_airplay::{AirPlayError, PlayOptions, Target};
use tokio::sync::broadcast;

use crate::Speakers;

/// One call the plugin made, as recorded by `FakeSpeakers`.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    /// `discover(timeout)`.
    Discover(Duration),
    /// `resolve(host)`.
    Resolve(String),
    /// `load_clip(path)`.
    LoadClip(PathBuf),
    /// `play(...)`.
    Play {
        /// The targets.
        targets: Vec<Target>,
        /// The clip.
        clip: Clip,
        /// The options.
        opts: PlayOptions,
    },
    /// `stop(names)`.
    Stop(Vec<String>),
    /// `set_volume(...)`.
    SetVolume {
        /// The target's name.
        name: String,
        /// The volume.
        volume: f32,
    },
    /// `self_test(...)`.
    SelfTest {
        /// The target.
        target: Target,
        /// Whether it was the deep test.
        deep: bool,
    },
    /// `shutdown()`.
    Shutdown,
}

#[derive(Default)]
struct State {
    discover: VecDeque<Result<Vec<SpeakerInfo>, AirPlayError>>,
    hosts: HashMap<String, SocketAddr>,
    clips: HashMap<PathBuf, Clip>,
    play_failures: HashMap<String, AirPlayError>,
    self_tests: HashMap<String, Result<SelfTestReport, AirPlayError>>,
    playing: Vec<String>,
    calls: Vec<Call>,
}

/// A `Speakers` that returns what the test scripted and records what it was asked.
pub struct FakeSpeakers {
    state: Mutex<State>,
    events: broadcast::Sender<PlayerEvent>,
}

impl Default for FakeSpeakers {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeSpeakers {
    /// A fake with nothing scripted: discovery finds nothing, every play starts.
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(64);
        Self {
            state: Mutex::new(State::default()),
            events,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A panicking test thread must not hide the real failure behind a poisoned lock.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues a discovery result. Results are used in order; the last one repeats.
    pub fn push_discover(&self, result: Result<Vec<SpeakerInfo>, AirPlayError>) {
        self.state().discover.push_back(result);
    }

    /// Makes `resolve(host)` return `addr`.
    pub fn set_host(&self, host: &str, addr: SocketAddr) {
        self.state().hosts.insert(host.to_string(), addr);
    }

    /// Makes `load_clip(path)` return `clip`.
    pub fn set_clip(&self, path: &Path, clip: Clip) {
        self.state().clips.insert(path.to_path_buf(), clip);
    }

    /// Makes a play on the target called `name` fail with `error`.
    pub fn fail_play(&self, name: &str, error: AirPlayError) {
        self.state().play_failures.insert(name.to_string(), error);
    }

    /// Scripts the self-test result for the target called `name`.
    pub fn set_self_test(&self, name: &str, result: Result<SelfTestReport, AirPlayError>) {
        self.state().self_tests.insert(name.to_string(), result);
    }

    /// Sends a player event to every subscriber.
    pub fn emit(&self, event: PlayerEvent) {
        // No subscriber is not an error in a test.
        let _ = self.events.send(event);
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.state().calls.clone()
    }

    /// The names that are playing now.
    pub fn playing(&self) -> Vec<String> {
        self.state().playing.clone()
    }
}

#[async_trait]
impl Speakers for FakeSpeakers {
    async fn discover(&self, timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError> {
        let mut state = self.state();
        state.calls.push(Call::Discover(timeout));
        if state.discover.len() > 1 {
            state.discover.pop_front().unwrap_or_else(|| Ok(Vec::new()))
        } else {
            state
                .discover
                .front()
                .cloned()
                .unwrap_or_else(|| Ok(Vec::new()))
        }
    }

    async fn resolve(&self, host: &str) -> Result<SocketAddr, AirPlayError> {
        let mut state = self.state();
        state.calls.push(Call::Resolve(host.to_string()));
        state
            .hosts
            .get(host)
            .copied()
            .ok_or_else(|| AirPlayError::Unreachable(host.to_string()))
    }

    async fn load_clip(&self, path: &Path) -> Result<Clip, ClipError> {
        let mut state = self.state();
        state.calls.push(Call::LoadClip(path.to_path_buf()));
        state
            .clips
            .get(path)
            .cloned()
            .ok_or_else(|| ClipError::Io(path.display().to_string()))
    }

    async fn play(&self, targets: Vec<Target>, clip: Clip, opts: PlayOptions) -> PlayReport {
        let mut state = self.state();
        state.calls.push(Call::Play {
            targets: targets.clone(),
            clip,
            opts,
        });
        let mut report = PlayReport {
            started: Vec::new(),
            failed: Vec::new(),
        };
        for target in targets {
            match state.play_failures.get(&target.name) {
                Some(error) => report.failed.push((target.name, error.clone())),
                None => {
                    if !state.playing.contains(&target.name) {
                        state.playing.push(target.name.clone());
                    }
                    report.started.push(target.name);
                }
            }
        }
        report
    }

    async fn stop(&self, names: &[String]) -> Vec<String> {
        let mut state = self.state();
        state.calls.push(Call::Stop(names.to_vec()));
        let (stopped, still): (Vec<String>, Vec<String>) = std::mem::take(&mut state.playing)
            .into_iter()
            .partition(|n| names.is_empty() || names.contains(n));
        state.playing = still;
        stopped
    }

    async fn set_volume(&self, name: &str, volume: f32) -> bool {
        let mut state = self.state();
        state.calls.push(Call::SetVolume {
            name: name.to_string(),
            volume,
        });
        state.playing.iter().any(|n| n == name)
    }

    async fn self_test(&self, target: Target, deep: bool) -> Result<SelfTestReport, AirPlayError> {
        let mut state = self.state();
        state.calls.push(Call::SelfTest {
            target: target.clone(),
            deep,
        });
        state
            .self_tests
            .get(&target.name)
            .cloned()
            .unwrap_or_else(|| {
                Ok(SelfTestReport {
                    name: target.name.clone(),
                    model: None,
                    source_version: None,
                    connect_ms: 1,
                    pair_ms: 1,
                    stream_ms: deep.then_some(1),
                })
            })
    }

    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.events.subscribe()
    }

    async fn shutdown(&self) {
        let mut state = self.state();
        state.calls.push(Call::Shutdown);
        state.playing.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    fn info(name: &str) -> SpeakerInfo {
        SpeakerInfo {
            name: name.to_string(),
            host: format!("{name}.local"),
            addrs: vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2))],
            port: 7000,
            device_id: "AA:BB:CC:DD:EE:FF".to_string(),
            model: "AudioAccessory5,1".to_string(),
            os_version: None,
            source_version: None,
            features: 0,
            flags: 0,
            acl: None,
        }
    }

    fn target(name: &str) -> Target {
        Target {
            name: name.to_string(),
            addr: SocketAddr::from(([10, 0, 0, 2], 7000)),
        }
    }

    #[tokio::test]
    async fn scripted_discovery_results_come_back_in_order_and_the_last_repeats() {
        let fake = FakeSpeakers::new();
        assert_eq!(fake.discover(Duration::from_secs(1)).await, Ok(Vec::new()));
        fake.push_discover(Ok(vec![info("Kitchen")]));
        fake.push_discover(Err(AirPlayError::Timeout("answers".into())));
        assert_eq!(
            fake.discover(Duration::from_secs(2)).await.unwrap()[0].name,
            "Kitchen"
        );
        assert_eq!(
            fake.discover(Duration::from_secs(3)).await,
            Err(AirPlayError::Timeout("answers".into()))
        );
        assert_eq!(
            fake.discover(Duration::from_secs(4)).await,
            Err(AirPlayError::Timeout("answers".into()))
        );
        assert_eq!(
            fake.calls(),
            [
                Call::Discover(Duration::from_secs(1)),
                Call::Discover(Duration::from_secs(2)),
                Call::Discover(Duration::from_secs(3)),
                Call::Discover(Duration::from_secs(4)),
            ]
        );
    }

    #[tokio::test]
    async fn hosts_resolve_and_unknown_hosts_are_unreachable() {
        let fake = FakeSpeakers::new();
        let addr = SocketAddr::from(([10, 0, 0, 9], 7000));
        fake.set_host("homepod.local", addr);
        assert_eq!(fake.resolve("homepod.local").await, Ok(addr));
        assert_eq!(
            fake.resolve("nowhere").await,
            Err(AirPlayError::Unreachable("nowhere".into()))
        );
        assert_eq!(fake.calls().len(), 2);
    }

    #[tokio::test]
    async fn missing_clips_are_io_errors() {
        let fake = FakeSpeakers::new();
        let path = Path::new("media/none.wav");
        assert_eq!(
            fake.load_clip(path).await,
            Err(ClipError::Io("media/none.wav".into()))
        );
        assert_eq!(fake.calls(), [Call::LoadClip(path.to_path_buf())]);
    }

    #[tokio::test]
    async fn volume_and_stop_follow_what_is_playing() {
        let fake = FakeSpeakers::new();
        assert!(!fake.set_volume("Kitchen", 0.3).await);
        assert_eq!(fake.stop(&[]).await, Vec::<String>::new());
        assert!(fake.subscribe().try_recv().is_err());
        fake.emit(PlayerEvent::Started {
            name: "Kitchen".into(),
        });
        fake.shutdown().await;
        assert_eq!(fake.calls().last(), Some(&Call::Shutdown));
    }

    #[tokio::test]
    async fn self_test_is_scripted_per_name() {
        let fake = FakeSpeakers::new();
        fake.set_self_test("Kitchen", Err(AirPlayError::Busy));
        assert_eq!(
            fake.self_test(target("Kitchen"), false).await,
            Err(AirPlayError::Busy)
        );
        let ok = fake.self_test(target("Master"), true).await.unwrap();
        assert_eq!(ok.name, "Master");
        assert_eq!(ok.stream_ms, Some(1));
        assert_eq!(fake.calls().len(), 2);
    }

    #[tokio::test]
    async fn events_reach_subscribers() {
        let fake = FakeSpeakers::new();
        let mut rx = fake.subscribe();
        fake.emit(PlayerEvent::Started {
            name: "Kitchen".into(),
        });
        assert_eq!(
            rx.recv().await.unwrap(),
            PlayerEvent::Started {
                name: "Kitchen".into()
            }
        );
    }

    // Needs a Clip, and every way to make one is card AU's.
    #[tokio::test]
    #[ignore = "until card AU"]
    async fn play_reports_started_and_failed_targets() {
        let fake = FakeSpeakers::new();
        fake.fail_play("Master", AirPlayError::Busy);
        let opts = PlayOptions {
            volume: None,
            repeat: lar_airplay::Repeat::Once,
            max_duration: None,
        };
        let report = fake
            .play(
                vec![target("Kitchen"), target("Master")],
                Clip::silence(10),
                opts,
            )
            .await;
        assert_eq!(report.started, ["Kitchen"]);
        assert_eq!(report.failed, [("Master".to_string(), AirPlayError::Busy)]);
        assert_eq!(fake.playing(), ["Kitchen"]);
        assert!(fake.set_volume("Kitchen", 0.3).await);
        assert_eq!(fake.stop(&["Kitchen".to_string()]).await, ["Kitchen"]);
        assert!(fake.playing().is_empty());
    }
}

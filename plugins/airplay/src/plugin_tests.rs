//! Tests of the plugin over `FakeSpeakers` and `FakeBackend`, in paused time. No network, no sound.
//!

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use lar_airplay::audio::Clip;
use lar_airplay::discovery::SpeakerInfo;
use lar_airplay::player::PlayerEvent;
use lar_airplay::{AirPlayError, PlayEnd, PlayOptions, Repeat, Target};
use lar_plugin_api::testing::{FakeBackend, fake_ctx, test_http_client};
use lar_plugin_api::{
    ActionCall, Attributes, Ctx, EntityId, Health, Integration, PluginConfig, PluginError,
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::actions::{SILENCE_MS, TONE_HZ, TONE_MS};
use crate::fake::{Call, FakeSpeakers};
use crate::{Airplay, entity_id};

const FOUR: &str = "\
speakers:
  - name: Kitchen
  - name: Living Room
  - name: Master
    volume: 0.6
  - name: Master Bath
    host: 192.168.68.83
";

/// The same four names, all by address, so no discovery answer is needed.
const FOUR_BY_HOST: &str = "\
speakers:
  - name: Kitchen
    host: 10.0.0.1
  - name: Living Room
    host: 10.0.0.2
  - name: Master
    host: 10.0.0.3
    volume: 0.6
  - name: Master Bath
    host: 10.0.0.4
";

/// Four speakers found by discovery only.
const FOUR_BY_DISCOVERY: &str = "\
speakers:
  - name: Kitchen
  - name: Living Room
  - name: Master
    volume: 0.6
  - name: Master Bath
";

fn config(text: &str) -> PluginConfig {
    PluginConfig {
        path: PathBuf::from("/cfg/plugins/airplay.yaml"),
        text: text.to_string(),
        redact: vec![],
    }
}

fn info(name: &str, last: u8) -> SpeakerInfo {
    SpeakerInfo {
        name: name.to_string(),
        host: format!("{}.local", name.replace(' ', "-")),
        addrs: vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, last))],
        port: 7000,
        device_id: format!("AA:BB:CC:DD:EE:{last:02X}"),
        model: "AudioAccessory5,1".to_string(),
        os_version: Some("18.1".to_string()),
        source_version: Some("690.7.1".to_string()),
        // AirPlay 2 (bit 38) with transient pairing (bit 43), as the HomePods advertise.
        features: (1 << 38) | (1 << 43),
        flags: 0,
        acl: None,
    }
}

fn addr(last: u8) -> SocketAddr {
    SocketAddr::from(([10, 0, 0, last], 7000))
}

fn id(name: &str) -> EntityId {
    // Accepts "Living Room" or "media_player.living_room".
    EntityId::new(name).unwrap_or_else(|_| entity_id(name))
}

type Cancel = Box<dyn Fn() + Send + Sync>;

/// A context on `backend`. The cancellation token's type is not nameable here (this crate has no
/// tokio-util), so a spare one comes from `fake_ctx` and is hidden behind a closure.
fn ctx_on(backend: &Arc<FakeBackend>) -> (Ctx, Cancel) {
    let (_, _, token) = fake_ctx("airplay");
    let ctx = Ctx::new(
        "airplay",
        backend.clone(),
        test_http_client(),
        token.clone(),
    );
    (ctx, Box::new(move || token.cancel()))
}

struct Rig {
    plugin: Arc<Airplay>,
    fake: Arc<FakeSpeakers>,
    ctx: Ctx,
    backend: Arc<FakeBackend>,
    cancel: Cancel,
}

async fn rig_on(backend: Arc<FakeBackend>, fake: Arc<FakeSpeakers>, yaml: &str) -> Rig {
    let (ctx, cancel) = ctx_on(&backend);
    let mut plugin = Airplay::with_test_speakers(fake.clone());
    plugin.setup(&ctx, &config(yaml)).await.unwrap();
    Rig {
        plugin: Arc::new(plugin),
        fake,
        ctx,
        backend,
        cancel,
    }
}

async fn rig(yaml: &str) -> Rig {
    rig_on(
        Arc::new(FakeBackend::new()),
        Arc::new(FakeSpeakers::new()),
        yaml,
    )
    .await
}

impl Rig {
    fn start(&self) -> JoinHandle<Result<(), PluginError>> {
        let plugin = self.plugin.clone();
        let ctx = self.ctx.clone();
        tokio::spawn(async move { plugin.run(ctx).await })
    }

    async fn call(
        &self,
        domain: &str,
        name: &str,
        target: &[&str],
        data: Value,
    ) -> Result<Value, PluginError> {
        let call = ActionCall {
            domain: domain.to_string(),
            name: name.to_string(),
            target: target.iter().map(|t| id(t)).collect(),
            data,
        };
        self.plugin.call(&self.ctx, call).await
    }

    async fn play(&self, target: &[&str], data: Value) -> Result<Value, PluginError> {
        self.call("media_player", "play_media", target, data).await
    }

    /// The newest published state and attributes of a speaker.
    fn state(&self, name: &str) -> (String, Attributes) {
        let want = id(name);
        let published = self.backend.published.lock().unwrap();
        let (_, state, attrs) = published
            .iter()
            .rev()
            .find(|(e, _, _)| *e == want)
            .unwrap_or_else(|| panic!("{want} was never published"));
        (state.clone(), attrs.clone())
    }

    fn health(&self) -> Option<Health> {
        self.backend.health.lock().unwrap().last().cloned()
    }

    fn plays(&self) -> Vec<(Vec<Target>, Clip, PlayOptions)> {
        self.fake
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::Play {
                    targets,
                    clip,
                    opts,
                } => Some((targets, clip, opts)),
                _ => None,
            })
            .collect()
    }
}

/// Lets spawned tasks run; in paused time this also moves the clock a little.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

fn names(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

fn error_text(r: Result<Value, PluginError>) -> String {
    r.unwrap_err().to_string()
}

fn started(name: &str) -> PlayerEvent {
    PlayerEvent::Started { name: name.into() }
}

#[tokio::test(start_paused = true)]
async fn setup_declares_four_entities_three_entity_actions_and_two_other_actions() {
    let (ctx, _cancel) = ctx_on(&Arc::new(FakeBackend::new()));
    let mut plugin = Airplay::with_test_speakers(Arc::new(FakeSpeakers::new()));
    let setup = plugin.setup(&ctx, &config(FOUR)).await.unwrap();
    let ids: Vec<&str> = setup.entities.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "media_player.kitchen",
            "media_player.living_room",
            "media_player.master",
            "media_player.master_bath"
        ]
    );
    assert_eq!(setup.entities[1].name.as_deref(), Some("Living Room"));
    let mut actions: Vec<String> = setup
        .actions
        .iter()
        .map(|a| format!("{}.{} {:?}", a.domain, a.name, a.kind))
        .collect();
    actions.sort();
    assert_eq!(
        actions,
        [
            "airplay.discover Service",
            "airplay.self_test Service",
            "media_player.media_stop Entity",
            "media_player.play_media Entity",
            "media_player.volume_set Entity",
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_bad_config_is_refused_in_setup() {
    let (ctx, _cancel) = ctx_on(&Arc::new(FakeBackend::new()));
    let mut plugin = Airplay::with_test_speakers(Arc::new(FakeSpeakers::new()));
    let err = plugin
        .setup(&ctx, &config("speakers: []\n"))
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Config(_)), "{err}");
}

#[tokio::test(start_paused = true)]
async fn discovery_finds_three_of_four_then_the_fourth_comes_back() {
    let fake = Arc::new(FakeSpeakers::new());
    let three = vec![
        info("Kitchen", 1),
        info("Living Room", 2),
        info("Master", 3),
    ];
    let mut all = three.clone();
    all.push(info("Master Bath", 4));
    fake.push_discover(Ok(three.clone()));
    fake.push_discover(Ok(three));
    fake.push_discover(Ok(all));
    let rig = rig_on(Arc::new(FakeBackend::new()), fake, FOUR_BY_DISCOVERY).await;
    let task = rig.start();
    settle().await;

    let (state, attrs) = rig.state("Kitchen");
    assert_eq!(state, "idle");
    assert_eq!(attrs["model"], "AudioAccessory5,1");
    assert_eq!(attrs["os_version"], "18.1");
    assert_eq!(attrs["address"], "10.0.0.1:7000");
    assert_eq!(rig.state("Living Room").0, "idle");
    assert_eq!(rig.state("Master").0, "idle");
    assert_eq!(rig.state("Master").1["volume_level"], json!(0.6));
    assert_eq!(rig.state("Master Bath").0, "unavailable");
    assert_eq!(
        rig.health(),
        Some(Health::Degraded(
            "Master Bath not found on the network".into()
        ))
    );

    // The second search misses it too.
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(rig.state("Master Bath").0, "unavailable");
    assert_eq!(rig.state("Kitchen").0, "idle");

    // The third finds it.
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(rig.state("Master Bath").0, "idle");
    assert_eq!(rig.health(), Some(Health::Ok));

    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_speaker_with_a_host_stays_idle_when_discovery_misses_it() {
    let rig = rig(FOUR).await;
    rig.fake.set_host("192.168.68.83", addr(83));
    let task = rig.start();
    settle().await;
    tokio::time::sleep(Duration::from_secs(1300)).await;

    let (state, attrs) = rig.state("Master Bath");
    assert_eq!(state, "idle");
    assert_eq!(attrs["address"], "10.0.0.83:7000");
    assert!(
        rig.fake
            .calls()
            .contains(&Call::Resolve("192.168.68.83".into()))
    );
    // The three without a host were never found.
    assert_eq!(rig.state("Kitchen").0, "unavailable");

    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_host_that_does_not_resolve_makes_the_speaker_unavailable() {
    let rig = rig(FOUR_BY_HOST).await;
    for (host, last) in [("10.0.0.1", 1), ("10.0.0.2", 2), ("10.0.0.3", 3)] {
        rig.fake.set_host(host, addr(last));
    }
    let task = rig.start();
    settle().await;
    assert_eq!(rig.state("Kitchen").0, "idle");
    let (state, attrs) = rig.state("Master Bath");
    assert_eq!(state, "unavailable");
    assert_eq!(attrs["last_error"], "can't reach 10.0.0.4");
    let Some(Health::Degraded(why)) = rig.health() else {
        panic!("{:?}", rig.health());
    };
    assert!(why.contains("Master Bath"), "{why}");
    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn play_media_with_the_tone_starts_two_speakers_and_events_drive_the_state() {
    let fake = Arc::new(FakeSpeakers::new());
    fake.push_discover(Ok(vec![
        info("Kitchen", 1),
        info("Living Room", 2),
        info("Master", 3),
        info("Master Bath", 4),
    ]));
    let rig = rig_on(Arc::new(FakeBackend::new()), fake, FOUR_BY_DISCOVERY).await;
    let task = rig.start();
    settle().await;

    let result = rig
        .play(
            &["media_player.kitchen", "media_player.living_room"],
            json!({"media_content_id": "builtin:tone"}),
        )
        .await
        .unwrap();
    assert_eq!(
        result,
        json!({"started": ["media_player.kitchen", "media_player.living_room"], "failed": {}})
    );
    let plays = rig.plays();
    assert_eq!(plays.len(), 1);
    let (targets, clip, opts) = &plays[0];
    assert_eq!(
        *targets,
        [
            Target {
                name: "Kitchen".into(),
                addr: addr(1)
            },
            Target {
                name: "Living Room".into(),
                addr: addr(2)
            }
        ]
    );
    assert_eq!(*clip, Clip::tone(TONE_HZ, TONE_MS));
    assert_eq!(
        *opts,
        PlayOptions {
            volume: Some(0.5),
            repeat: Repeat::Once,
            max_duration: Some(Duration::from_secs(1800)),
        }
    );

    rig.fake.emit(started("Kitchen"));
    rig.fake.emit(started("Living Room"));
    settle().await;
    let (state, attrs) = rig.state("Kitchen");
    assert_eq!(state, "playing");
    assert_eq!(attrs["media_content_id"], "builtin:tone");
    assert_eq!(rig.state("Living Room").0, "playing");
    assert_eq!(rig.state("Master").0, "idle");

    rig.fake.emit(PlayerEvent::Ended {
        name: "Kitchen".into(),
        end: Ok(PlayEnd::Finished),
    });
    settle().await;
    let (state, attrs) = rig.state("Kitchen");
    assert_eq!(state, "idle");
    assert!(!attrs.contains_key("media_content_id"));
    assert_eq!(rig.state("Living Room").0, "playing");

    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn volume_comes_from_the_data_then_the_stored_level_then_the_speaker_then_the_default() {
    let rig = rig(FOUR_BY_HOST).await;
    for (host, last) in [("10.0.0.1", 1), ("10.0.0.2", 2), ("10.0.0.3", 3)] {
        rig.fake.set_host(host, addr(last));
    }
    let silence = json!({"media_content_id": "builtin:silence"});
    let volume_of = |rig: &Rig, name: &str| {
        rig.plays()
            .iter()
            .rev()
            .find(|(t, _, _)| t.iter().any(|t| t.name == name))
            .and_then(|(_, _, o)| o.volume)
    };

    // The default, the speaker's own, then the data.
    rig.play(
        &["media_player.living_room", "media_player.master"],
        silence.clone(),
    )
    .await
    .unwrap();
    assert_eq!(volume_of(&rig, "Living Room"), Some(0.5));
    assert_eq!(volume_of(&rig, "Master"), Some(0.6));
    rig.play(
        &["media_player.master"],
        json!({"media_content_id": "builtin:silence", "volume": 0.9}),
    )
    .await
    .unwrap();
    assert_eq!(volume_of(&rig, "Master"), Some(0.9));

    // volume_set stores a level that beats the speaker's own and the default, and the data beats it.
    rig.call(
        "media_player",
        "volume_set",
        &["media_player.master", "media_player.living_room"],
        json!({"volume_level": 0.3}),
    )
    .await
    .unwrap();
    rig.play(
        &["media_player.master", "media_player.living_room"],
        silence,
    )
    .await
    .unwrap();
    assert_eq!(volume_of(&rig, "Master"), Some(0.3));
    assert_eq!(volume_of(&rig, "Living Room"), Some(0.3));
    rig.play(
        &["media_player.master"],
        json!({"media_content_id": "builtin:silence", "volume": 0.0}),
    )
    .await
    .unwrap();
    assert_eq!(volume_of(&rig, "Master"), Some(0.0));
}

#[tokio::test(start_paused = true)]
async fn bad_repeat_and_max_duration_values_are_errors_that_name_the_field() {
    let rig = rig(FOUR_BY_HOST).await;
    for bad in [
        json!(0),
        json!(1001),
        json!("always"),
        json!(-1),
        json!(2.5),
    ] {
        let err = error_text(
            rig.play(
                &["media_player.kitchen"],
                json!({"media_content_id": "builtin:silence", "repeat": bad}),
            )
            .await,
        );
        assert!(err.contains("repeat"), "{bad}: {err}");
    }
    for bad in [json!(1801), json!(0), json!("soon")] {
        let err = error_text(
            rig.play(
                &["media_player.kitchen"],
                json!({"media_content_id": "builtin:silence", "max_duration": bad}),
            )
            .await,
        );
        assert!(err.contains("max_duration"), "{bad}: {err}");
    }
    let err = error_text(
        rig.play(
            &["media_player.kitchen"],
            json!({"media_content_id": "builtin:silence", "volume": 1.5}),
        )
        .await,
    );
    assert!(err.contains("volume"), "{err}");
    let err = error_text(rig.play(&["media_player.kitchen"], json!({})).await);
    assert!(err.contains("media_content_id"), "{err}");
    assert!(rig.plays().is_empty());
}

#[tokio::test(start_paused = true)]
async fn repeat_and_max_duration_values_become_play_options() {
    let rig = rig(FOUR_BY_HOST).await;
    rig.fake.set_host("10.0.0.1", addr(1));
    let cases = [
        (json!({}), Repeat::Once, Duration::from_secs(1800)),
        (
            json!({"repeat": "forever"}),
            Repeat::Forever,
            Duration::from_secs(1800),
        ),
        (
            json!({"repeat": 3}),
            Repeat::Times(3),
            Duration::from_secs(1800),
        ),
        (
            json!({"repeat": "once", "max_duration": 60}),
            Repeat::Once,
            Duration::from_secs(60),
        ),
        (
            json!({"max_duration": 1800}),
            Repeat::Once,
            Duration::from_secs(1800),
        ),
    ];
    for (extra, repeat, max) in cases {
        let mut data = json!({"media_content_id": "builtin:silence"});
        data.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        rig.play(&["media_player.kitchen"], data).await.unwrap();
        let last = rig.plays().pop().unwrap().2;
        assert_eq!(last.repeat, repeat);
        assert_eq!(last.max_duration, Some(max));
    }
}

#[tokio::test(start_paused = true)]
async fn files_must_stay_inside_the_media_folder_and_load_errors_come_back() {
    let rig = rig(FOUR_BY_HOST).await;
    rig.fake.set_host("10.0.0.1", addr(1));
    for bad in ["../secrets.yaml", "/etc/passwd", "a/../../b.wav", ""] {
        let err = error_text(
            rig.play(&["media_player.kitchen"], json!({"media_content_id": bad}))
                .await,
        );
        assert!(err.contains("media_content_id"), "{bad}: {err}");
    }
    assert!(
        !rig.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::LoadClip(_)))
    );

    // A file nobody scripted: the fake says it can't read it, and the text reaches the caller.
    let err = error_text(
        rig.play(
            &["media_player.kitchen"],
            json!({"media_content_id": "intruder.wav"}),
        )
        .await,
    );
    assert!(
        err.contains("intruder.wav") && err.contains("can't read"),
        "{err}"
    );
    assert_eq!(
        rig.fake.calls(),
        [Call::LoadClip(PathBuf::from("/cfg/media/intruder.wav"))]
    );
}

#[tokio::test(start_paused = true)]
async fn a_media_file_is_read_from_the_media_folder_of_the_config_directory() {
    let rig = rig(FOUR_BY_HOST).await;
    rig.fake.set_host("10.0.0.1", addr(1));
    let clip = Clip::silence(10);
    rig.fake
        .set_clip(&PathBuf::from("/cfg/media/intruder.wav"), clip.clone());
    rig.play(
        &["media_player.kitchen"],
        json!({"media_content_id": "intruder.wav"}),
    )
    .await
    .unwrap();
    assert_eq!(rig.plays()[0].1, clip);
}

#[tokio::test(start_paused = true)]
async fn a_busy_target_is_listed_as_failed_and_named_in_health() {
    let rig = rig(FOUR_BY_HOST).await;
    for (host, last) in [
        ("10.0.0.1", 1),
        ("10.0.0.2", 2),
        ("10.0.0.3", 3),
        ("10.0.0.4", 4),
    ] {
        rig.fake.set_host(host, addr(last));
    }
    rig.fake.fail_play("Living Room", AirPlayError::Busy);
    let task = rig.start();
    settle().await;
    assert_eq!(rig.health(), Some(Health::Ok));

    let result = rig
        .play(
            &["media_player.kitchen", "media_player.living_room"],
            json!({"media_content_id": "builtin:silence"}),
        )
        .await
        .unwrap();
    assert_eq!(
        result,
        json!({
            "started": ["media_player.kitchen"],
            "failed": {"media_player.living_room": "the speaker is busy"}
        })
    );
    assert_eq!(
        rig.state("Living Room").1["last_error"],
        "the speaker is busy"
    );
    let Some(Health::Degraded(why)) = rig.health() else {
        panic!("{:?}", rig.health());
    };
    assert!(why.contains("Living Room") && why.contains("busy"), "{why}");
    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn when_every_target_fails_the_action_errors_with_each_reason() {
    let rig = rig(FOUR_BY_HOST).await;
    rig.fake.set_host("10.0.0.1", addr(1));
    rig.fake.set_host("10.0.0.2", addr(2));
    rig.fake.fail_play("Kitchen", AirPlayError::Busy);
    rig.fake.fail_play(
        "Living Room",
        AirPlayError::Unreachable("10.0.0.2".to_string()),
    );
    let err = error_text(
        rig.play(
            &["media_player.kitchen", "media_player.living_room"],
            json!({"media_content_id": "builtin:silence"}),
        )
        .await,
    );
    assert!(err.contains("the speaker is busy"), "{err}");
    assert!(err.contains("can't reach 10.0.0.2"), "{err}");
    assert!(err.contains("media_player.kitchen"), "{err}");
    // The unreachable one is now unavailable.
    rig.plugin.core().unwrap().sync(&rig.ctx);
    assert_eq!(rig.state("Living Room").0, "unavailable");
}

#[tokio::test(start_paused = true)]
async fn media_stop_calls_stop_with_the_names_and_returns_the_stopped_speakers() {
    let rig = rig(FOUR_BY_HOST).await;
    rig.fake.set_host("10.0.0.1", addr(1));
    rig.fake.set_host("10.0.0.2", addr(2));
    rig.play(
        &["media_player.kitchen", "media_player.living_room"],
        json!({"media_content_id": "builtin:silence"}),
    )
    .await
    .unwrap();
    let result = rig
        .call(
            "media_player",
            "media_stop",
            &["media_player.kitchen"],
            json!({}),
        )
        .await
        .unwrap();
    assert_eq!(result, json!({"stopped": ["media_player.kitchen"]}));
    assert_eq!(
        rig.fake.calls().last(),
        Some(&Call::Stop(vec!["Kitchen".into()]))
    );

    // No target: everything.
    let result = rig
        .call("media_player", "media_stop", &[], json!({}))
        .await
        .unwrap();
    assert_eq!(result, json!({"stopped": ["media_player.living_room"]}));
    assert_eq!(rig.fake.calls().last(), Some(&Call::Stop(vec![])));
}

#[tokio::test(start_paused = true)]
async fn volume_set_stores_the_level_and_only_a_playing_speaker_gets_it_now() {
    let rig = rig(FOUR_BY_HOST).await;
    for (host, last) in [
        ("10.0.0.1", 1),
        ("10.0.0.2", 2),
        ("10.0.0.3", 3),
        ("10.0.0.4", 4),
    ] {
        rig.fake.set_host(host, addr(last));
    }
    let task = rig.start();
    settle().await;

    let result = rig
        .call(
            "media_player",
            "volume_set",
            &["media_player.kitchen"],
            json!({"volume_level": 0.25}),
        )
        .await
        .unwrap();
    assert_eq!(result, json!({"volume_level": 0.25}));
    assert_eq!(rig.state("Kitchen").1["volume_level"], json!(0.25));
    assert!(
        !rig.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::SetVolume { .. }))
    );
    assert_eq!(
        rig.backend
            .kv
            .lock()
            .unwrap()
            .get("volume:kitchen")
            .unwrap(),
        b"0.25"
    );

    // Now it plays (the event is enough: the player is what says so).
    rig.fake.emit(started("Kitchen"));
    settle().await;
    rig.call(
        "media_player",
        "volume_set",
        &["media_player.kitchen"],
        json!({"volume_level": 0.75}),
    )
    .await
    .unwrap();
    assert_eq!(
        rig.fake.calls().last(),
        Some(&Call::SetVolume {
            name: "Kitchen".into(),
            volume: 0.75
        })
    );
    assert_eq!(rig.state("Kitchen").1["volume_level"], json!(0.75));

    let err = error_text(
        rig.call(
            "media_player",
            "volume_set",
            &["media_player.kitchen"],
            json!({"volume_level": 2}),
        )
        .await,
    );
    assert!(err.contains("volume_level"), "{err}");
    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn self_test_reports_each_speaker_and_a_failure_degrades_health() {
    let rig = rig(FOUR_BY_HOST).await;
    for (host, last) in [
        ("10.0.0.1", 1),
        ("10.0.0.2", 2),
        ("10.0.0.3", 3),
        ("10.0.0.4", 4),
    ] {
        rig.fake.set_host(host, addr(last));
    }
    let task = rig.start();
    settle().await;
    assert_eq!(rig.health(), Some(Health::Ok));

    let result = rig
        .call("airplay", "self_test", &[], json!({}))
        .await
        .unwrap();
    assert_eq!(result["ok"].as_array().unwrap().len(), 4);
    assert_eq!(result["failed"], json!({}));
    assert_eq!(result["reports"]["media_player.kitchen"]["connect_ms"], 1);
    assert!(
        rig.fake
            .calls()
            .iter()
            .all(|c| !matches!(c, Call::SelfTest { deep: true, .. }))
    );

    rig.fake
        .set_self_test("Master", Err(AirPlayError::Pairing("no".into())));
    let result = rig
        .call(
            "airplay",
            "self_test",
            &[],
            json!({"deep": true, "entity_id": "media_player.master"}),
        )
        .await
        .unwrap();
    assert_eq!(names(&result["ok"]), Vec::<String>::new());
    assert_eq!(
        result["failed"],
        json!({"media_player.master": "pairing failed: no"})
    );
    assert!(matches!(
        rig.fake.calls().last(),
        Some(Call::SelfTest { deep: true, target, .. }) if target.name == "Master"
    ));
    let Some(Health::Degraded(why)) = rig.health() else {
        panic!("{:?}", rig.health());
    };
    assert!(
        why.contains("Master") && why.contains("pairing failed"),
        "{why}"
    );

    // It recovers with the next good test.
    rig.fake.set_self_test(
        "Master",
        Ok(lar_airplay::session::SelfTestReport {
            name: "Master".into(),
            model: None,
            source_version: None,
            connect_ms: 2,
            pair_ms: 2,
            stream_ms: None,
        }),
    );
    rig.call(
        "airplay",
        "self_test",
        &[],
        json!({"entity_id": "media_player.master"}),
    )
    .await
    .unwrap();
    assert_eq!(rig.health(), Some(Health::Ok));

    let err = error_text(
        rig.call(
            "airplay",
            "self_test",
            &[],
            json!({"entity_id": "media_player.nope"}),
        )
        .await,
    );
    assert!(err.contains("media_player.nope"), "{err}");
    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn discover_returns_a_table_with_the_reason_for_each_speaker() {
    let rig = rig(FOUR_BY_DISCOVERY).await;
    let mut pin = info("Den", 9);
    pin.flags = 0x8;
    rig.fake
        .push_discover(Ok(vec![info("Kitchen", 1), pin.clone()]));
    let result = rig
        .call("airplay", "discover", &[], json!({}))
        .await
        .unwrap();
    let rows = result["speakers"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "Kitchen");
    assert_eq!(rows[0]["model"], "AudioAccessory5,1");
    assert_eq!(rows[0]["os_version"], "18.1");
    assert_eq!(rows[0]["address"], "10.0.0.1:7000");
    assert_eq!(rows[0]["usable"], "usable");
    assert_eq!(rows[0]["configured"], true);
    assert_eq!(rows[1]["name"], "Den");
    assert_eq!(rows[1]["usable"], json!(pin.usable().unwrap_err()));
    assert_eq!(rows[1]["configured"], false);
}

#[tokio::test(start_paused = true)]
async fn a_target_that_is_not_one_of_these_speakers_is_an_error() {
    let rig = rig(FOUR_BY_HOST).await;
    for call in [
        ("play_media", json!({"media_content_id": "builtin:tone"})),
        ("media_stop", json!({})),
        ("volume_set", json!({"volume_level": 0.5})),
    ] {
        let err = error_text(
            rig.call(
                "media_player",
                call.0,
                &["media_player.garage_speaker"],
                call.1,
            )
            .await,
        );
        assert!(
            err.contains("media_player.garage_speaker"),
            "{}: {err}",
            call.0
        );
    }
    assert!(rig.fake.calls().is_empty());
    let err = error_text(rig.call("media_player", "eject", &[], json!({})).await);
    assert!(err.contains("eject"), "{err}");
}

#[tokio::test(start_paused = true)]
async fn a_retry_sets_last_error_and_the_speaker_keeps_playing() {
    let rig = rig(FOUR_BY_HOST).await;
    for (host, last) in [
        ("10.0.0.1", 1),
        ("10.0.0.2", 2),
        ("10.0.0.3", 3),
        ("10.0.0.4", 4),
    ] {
        rig.fake.set_host(host, addr(last));
    }
    let task = rig.start();
    settle().await;
    rig.fake.emit(started("Kitchen"));
    settle().await;
    rig.fake.emit(PlayerEvent::Retrying {
        name: "Kitchen".into(),
        error: AirPlayError::Closed,
        attempt: 1,
        wait: Duration::from_secs(1),
    });
    settle().await;
    let (state, attrs) = rig.state("Kitchen");
    assert_eq!(state, "playing");
    assert_eq!(attrs["last_error"], "the connection closed");

    // Playing again clears it; an end with an error is shown after the speaker went idle.
    rig.fake.emit(started("Kitchen"));
    settle().await;
    assert!(!rig.state("Kitchen").1.contains_key("last_error"));
    rig.fake.emit(PlayerEvent::Ended {
        name: "Kitchen".into(),
        end: Err(AirPlayError::Closed),
    });
    settle().await;
    let (state, attrs) = rig.state("Kitchen");
    assert_eq!(state, "idle");
    assert_eq!(attrs["last_error"], "the connection closed");
    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn cancellation_shuts_the_speakers_down_and_run_returns_within_three_seconds() {
    let rig = rig(FOUR_BY_HOST).await;
    let task = rig.start();
    settle().await;
    (rig.cancel)();
    let done = tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .expect("run returned in time");
    done.unwrap().unwrap();
    assert_eq!(rig.fake.calls().last(), Some(&Call::Shutdown));
}

#[tokio::test(start_paused = true)]
async fn a_restart_keeps_the_stored_volumes_and_the_sender_id() {
    let backend = Arc::new(FakeBackend::new());
    let first = rig_on(backend.clone(), Arc::new(FakeSpeakers::new()), FOUR_BY_HOST).await;
    first
        .call(
            "media_player",
            "volume_set",
            &["media_player.master"],
            json!({"volume_level": 0.2}),
        )
        .await
        .unwrap();
    let (ctx, _cancel) = ctx_on(&backend);
    let id_before = crate::real::sender_identity(&ctx).await;
    assert!(id_before.device_id.starts_with("02:"));
    drop(first);

    let second = rig_on(backend.clone(), Arc::new(FakeSpeakers::new()), FOUR_BY_HOST).await;
    let task = second.start();
    settle().await;
    assert_eq!(second.state("Master").1["volume_level"], json!(0.2));
    // The speaker's own 0.6 and the default 0.5 still apply where nothing was stored.
    assert_eq!(second.state("Kitchen").1["volume_level"], json!(0.5));
    (second.cancel)();
    task.await.unwrap().unwrap();

    let id_after = crate::real::sender_identity(&ctx).await;
    assert_eq!(id_before, id_after);
}

#[tokio::test(start_paused = true)]
async fn a_discovered_speaker_that_fails_usable_is_refused_and_not_played() {
    let fake = Arc::new(FakeSpeakers::new());
    let mut pin = info("Living Room", 2);
    pin.flags = 0x8;
    let reason = pin.usable().unwrap_err();
    fake.push_discover(Ok(vec![info("Kitchen", 1), pin]));
    let rig = rig_on(Arc::new(FakeBackend::new()), fake, FOUR_BY_DISCOVERY).await;
    let task = rig.start();
    settle().await;

    let result = rig
        .play(
            &["media_player.kitchen", "media_player.living_room"],
            json!({"media_content_id": "builtin:silence"}),
        )
        .await
        .unwrap();
    assert_eq!(
        result,
        json!({
            "started": ["media_player.kitchen"],
            "failed": {"media_player.living_room": reason}
        })
    );
    let plays = rig.plays();
    assert_eq!(plays.len(), 1);
    assert_eq!(plays[0].0.len(), 1);
    assert_eq!(plays[0].0[0].name, "Kitchen");
    assert_eq!(plays[0].1, Clip::silence(SILENCE_MS));

    // Only the refused speaker: the action errors and nothing is played.
    let err = error_text(
        rig.play(
            &["media_player.living_room"],
            json!({"media_content_id": "builtin:silence"}),
        )
        .await,
    );
    assert!(err.contains(&reason), "{err}");
    assert_eq!(rig.plays().len(), 1);
    (rig.cancel)();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_speaker_with_a_host_and_no_discovery_info_is_still_tried() {
    let rig = rig(FOUR_BY_HOST).await;
    rig.fake.set_host("10.0.0.1", addr(1));
    let result = rig
        .play(
            &["media_player.kitchen"],
            json!({"media_content_id": "builtin:silence"}),
        )
        .await
        .unwrap();
    assert_eq!(result["started"], json!(["media_player.kitchen"]));
    assert_eq!(rig.plays()[0].0[0].addr, addr(1));
}

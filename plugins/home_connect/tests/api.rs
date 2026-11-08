//! The Home Connect client against the mock cloud (card HA).
//!
//! The crate's modules are private and card HA does not own `lib.rs`, so this test compiles the
//! three source files into the test crate directly.

#[path = "../src/api.rs"]
mod api;
#[path = "../src/keys.rs"]
mod keys;
#[path = "../src/sse.rs"]
mod sse;

use std::time::Duration;

use api::{DevicePoll, HcApi, Secret};
use lar_plugin_api::testing::test_http_client;
use mock_cloud::MockCloud;
use serde_json::json;
use sse::{SseEvent, SseParser};

const CLIENT: &str = "client-id";
const SECRET: &str = "client-secret";

struct Fixture {
    cloud: MockCloud,
    api: HcApi,
    token: String,
    ha_id: String,
}

async fn fixture() -> Fixture {
    let cloud = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let api = HcApi::new(test_http_client(), &cloud.base("home_connect"));
    let auth = api.device_start(CLIENT, "IdentifyAppliance").await.unwrap();
    let mut token = None;
    for _ in 0..5 {
        if let DevicePoll::Tokens(t) = api
            .device_poll(CLIENT, SECRET, auth.device_code.expose())
            .await
            .unwrap()
        {
            token = Some(t.access_token.expose().to_string());
            break;
        }
    }
    let ha_id = cloud.home_connect.ha_id();
    cloud
        .home_connect
        .set_delays(Duration::from_millis(30), Duration::from_millis(30));
    Fixture {
        cloud,
        api,
        token: token.unwrap(),
        ha_id,
    }
}

/// Polls `f` for up to 2 s of real time.
async fn eventually(mut f: impl FnMut() -> bool) {
    for _ in 0..200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition not reached");
}

#[tokio::test]
async fn device_flow_pending_then_tokens() {
    let cloud = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let api = HcApi::new(test_http_client(), &cloud.base("home_connect"));
    let auth = api
        .device_start(CLIENT, "IdentifyAppliance Monitor")
        .await
        .unwrap();
    assert_eq!(auth.verification_uri, "https://verify.home-connect.com");
    assert_eq!((auth.expires_in, auth.interval), (300, 5));
    let code = auth.device_code.expose();
    assert_eq!(
        api.device_poll(CLIENT, SECRET, code).await.unwrap(),
        DevicePoll::Pending
    );
    let DevicePoll::Tokens(t) = api.device_poll(CLIENT, SECRET, code).await.unwrap() else {
        panic!("expected tokens");
    };
    assert_eq!(t.expires_in, 86400);
    assert!(t.refresh_token.is_some());
    // The request log shows the grant and never the secrets.
    let log = cloud.home_connect.requests();
    let polls: Vec<_> = log
        .iter()
        .filter(|r| r.path == "/security/oauth/token")
        .collect();
    assert_eq!(polls.len(), 2);
    assert_eq!(polls[0].body["grant_type"], "device_code");
    assert!(polls[0].body.get("client_secret").is_none());
    // A used code is gone.
    let again = api.device_poll(CLIENT, SECRET, code).await.unwrap_err();
    assert_eq!(again.key, "expired_token");
}

#[tokio::test]
async fn device_flow_denied() {
    let cloud = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    cloud.home_connect.deny_device_flow();
    let api = HcApi::new(test_http_client(), &cloud.base("home_connect"));
    let auth = api.device_start(CLIENT, "IdentifyAppliance").await.unwrap();
    let e = api
        .device_poll(CLIENT, SECRET, auth.device_code.expose())
        .await
        .unwrap_err();
    assert_eq!((e.status, e.key.as_str()), (400, "access_denied"));
}

#[tokio::test]
async fn refresh_gives_a_new_access_token() {
    let cloud = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let api = HcApi::new(test_http_client(), &cloud.base("home_connect"));
    let auth = api.device_start(CLIENT, "IdentifyAppliance").await.unwrap();
    let code = auth.device_code.expose();
    api.device_poll(CLIENT, SECRET, code).await.unwrap();
    let DevicePoll::Tokens(first) = api.device_poll(CLIENT, SECRET, code).await.unwrap() else {
        panic!("expected tokens");
    };
    let refresh = first.refresh_token.unwrap();
    cloud.home_connect.expire_tokens();
    let e = api
        .appliances(first.access_token.expose())
        .await
        .unwrap_err();
    assert!(e.is_unauthorized());
    let second = api.refresh(SECRET, refresh.expose()).await.unwrap();
    assert_ne!(second.access_token, first.access_token);
    assert_eq!(
        api.appliances(second.access_token.expose())
            .await
            .unwrap()
            .len(),
        1
    );
    let bad = api.refresh(SECRET, "nope").await.unwrap_err();
    assert_eq!(bad.key, "invalid_grant");
}

#[tokio::test]
async fn read_calls() {
    let f = fixture().await;
    let list = f.api.appliances(&f.token).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].ha_id, f.ha_id);
    assert_eq!(list[0].name, "Dishwasher");
    assert_eq!(list[0].kind, "Dishwasher");
    assert!(list[0].connected);

    let status = f.api.status(&f.token, &f.ha_id).await.unwrap();
    let door = status.iter().find(|s| s.key == keys::DOOR_STATE).unwrap();
    assert_eq!(door.value, json!("BSH.Common.EnumType.DoorState.Closed"));
    let remote = status
        .iter()
        .find(|s| s.key == keys::REMOTE_START_ALLOWED)
        .unwrap();
    assert_eq!(remote.value, json!(true));

    let power = f
        .api
        .setting(&f.token, &f.ha_id, keys::POWER_STATE)
        .await
        .unwrap();
    assert_eq!(power.value, json!(keys::POWER_OFF));

    assert_eq!(
        f.api.active_program(&f.token, &f.ha_id).await.unwrap(),
        None
    );
    let programs = f.api.available_programs(&f.token, &f.ha_id).await.unwrap();
    assert!(programs.iter().any(|p| p.key.ends_with("Auto2")));

    // Every request carried the documented headers' effect: only the token matters to the mock,
    // so check the log saw each path once.
    let paths: Vec<_> = f
        .cloud
        .home_connect
        .requests()
        .into_iter()
        .filter(|r| r.path.starts_with("/api/"))
        .map(|r| r.path)
        .collect();
    assert_eq!(paths.len(), 5);
    assert!(paths[0].ends_with("/api/homeappliances"));
}

#[tokio::test]
async fn power_start_and_resume() {
    let f = fixture().await;
    let hc = &f.cloud.home_connect;
    f.api.set_power(&f.token, &f.ha_id, true).await.unwrap();
    eventually(|| hc.power()).await;
    assert_eq!(hc.operation_state(), "Ready");
    let put = hc
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert!(
        put.path
            .ends_with("/settings/BSH.Common.Setting.PowerState")
    );
    assert_eq!(
        put.body,
        json!({"data": {"key": keys::POWER_STATE, "value": keys::POWER_ON}})
    );

    let program = "Dishcare.Dishwasher.Program.Eco50";
    f.api
        .start_program(&f.token, &f.ha_id, program)
        .await
        .unwrap();
    let active = f
        .api
        .active_program(&f.token, &f.ha_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.key, program);
    eventually(|| hc.operation_state() == "Run").await;

    // Resume needs a pause first.
    let e = f.api.resume(&f.token, &f.ha_id).await.unwrap_err();
    assert_eq!(e.status, 409);
    hc.set_operation_state("Pause");
    f.api.resume(&f.token, &f.ha_id).await.unwrap();
    assert_eq!(hc.operation_state(), "Run");
    let last = hc.requests().into_iter().last().unwrap();
    assert_eq!(
        last.body,
        json!({"data": {"key": keys::RESUME_COMMAND, "value": true}})
    );

    f.api.set_power(&f.token, &f.ha_id, false).await.unwrap();
    assert!(!hc.power());
}

#[tokio::test]
async fn power_on_timeout_still_turns_on() {
    let f = fixture().await;
    f.cloud.home_connect.power_on_times_out(true);
    let e = f.api.set_power(&f.token, &f.ha_id, true).await.unwrap_err();
    assert_eq!(e.status, 504);
    assert!(f.cloud.home_connect.power());
}

#[tokio::test]
async fn conflict_key_comes_through() {
    let f = fixture().await;
    let hc = &f.cloud.home_connect;
    hc.set_power(true);
    hc.set_door("Open");
    let e = f
        .api
        .start_program(&f.token, &f.ha_id, "Dishcare.Dishwasher.Program.Auto2")
        .await
        .unwrap_err();
    assert_eq!(e.status, 409);
    assert_eq!(e.key, "SDK.Error.WrongDoorState");
    assert!(!e.description.is_empty());
    assert!(!e.is_unauthorized());
}

#[tokio::test]
async fn rate_limit_carries_retry_after() {
    let f = fixture().await;
    f.cloud.home_connect.fail_next_retry_after(1, 429, 7);
    let e = f.api.appliances(&f.token).await.unwrap_err();
    assert!(e.is_rate_limited());
    assert_eq!(e.retry_after, Some(Duration::from_secs(7)));
    // The failure was one-shot.
    f.api.appliances(&f.token).await.unwrap();
    f.cloud.home_connect.fail_next(2, 500);
    assert_eq!(f.api.appliances(&f.token).await.unwrap_err().status, 500);
    assert_eq!(
        f.api.appliances(&f.token).await.unwrap_err().retry_after,
        None
    );
    f.api.appliances(&f.token).await.unwrap();
}

#[tokio::test]
async fn unauthorized_is_distinct() {
    let f = fixture().await;
    let e = f.api.appliances("not-a-token").await.unwrap_err();
    assert!(e.is_unauthorized());
    assert!(!e.is_rate_limited() && !e.is_transport());
    f.cloud.home_connect.expire_tokens();
    assert!(
        f.api
            .status(&f.token, &f.ha_id)
            .await
            .unwrap_err()
            .is_unauthorized()
    );
    // The events call reports it the same way.
    assert!(f.api.events(&f.token).await.unwrap_err().is_unauthorized());
}

#[tokio::test]
async fn disconnected_appliance_conflicts_and_unreachable_server_is_transport() {
    let f = fixture().await;
    f.cloud.home_connect.disconnect();
    let e = f.api.status(&f.token, &f.ha_id).await.unwrap_err();
    assert_eq!(e.status, 409);
    f.cloud.home_connect.connect();
    f.api.status(&f.token, &f.ha_id).await.unwrap();
    let dead = HcApi::new(test_http_client(), "http://127.0.0.1:1");
    assert!(dead.appliances("t").await.unwrap_err().is_transport());
}

async fn next_events(
    resp: &mut reqwest::Response,
    parser: &mut SseParser,
    want: impl Fn(&SseEvent) -> bool,
) -> SseEvent {
    let read = async {
        loop {
            let chunk = resp.chunk().await.unwrap().expect("stream ended early");
            for ev in parser.feed(&chunk).unwrap() {
                if want(&ev) {
                    return ev;
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(3), read)
        .await
        .expect("event arrived")
}

#[tokio::test]
async fn event_stream_keepalive_then_status() {
    let f = fixture().await;
    let hc = &f.cloud.home_connect;
    hc.set_keepalive(Duration::from_millis(40));
    let mut resp = f.api.events(&f.token).await.unwrap();
    assert_eq!(resp.headers()["content-type"], "text/event-stream");
    let mut parser = SseParser::new();
    let ka = next_events(&mut resp, &mut parser, |e| e.event == "KEEP-ALIVE").await;
    assert_eq!(ka.id.as_deref(), Some(f.ha_id.as_str()));
    assert!(ka.data.is_empty());

    hc.set_door("Open");
    let st = next_events(&mut resp, &mut parser, |e| e.event == "STATUS").await;
    let v: serde_json::Value = serde_json::from_str(&st.data).unwrap();
    assert_eq!(v["items"][0]["key"], keys::DOOR_STATE);
    assert_eq!(v["items"][0]["value"], "BSH.Common.EnumType.DoorState.Open");
    assert_eq!(st.id.as_deref(), Some(f.ha_id.as_str()));

    // Setting changes arrive as NOTIFY.
    hc.set_power(true);
    let n = next_events(&mut resp, &mut parser, |e| e.event == "NOTIFY").await;
    assert!(n.data.contains("PowerState.On"));
}

#[tokio::test]
async fn event_stream_drop_and_silence() {
    let f = fixture().await;
    let hc = &f.cloud.home_connect;
    hc.set_keepalive(Duration::from_millis(20));
    let mut resp = f.api.events(&f.token).await.unwrap();
    eventually(|| hc.open_streams() == 1).await;
    hc.drop_streams();
    let ended = tokio::time::timeout(Duration::from_secs(2), async {
        while resp.chunk().await.ok().flatten().is_some() {}
    })
    .await;
    assert!(ended.is_ok(), "stream ended after drop_streams");

    // Silent: the stream stays open and nothing arrives.
    hc.go_silent();
    let mut quiet = f.api.events(&f.token).await.unwrap();
    hc.set_door("Open");
    let got = tokio::time::timeout(Duration::from_millis(200), quiet.chunk()).await;
    assert!(got.is_err(), "no data while silent");
}

#[tokio::test]
async fn secrets_do_not_show_in_debug() {
    let s = Secret::new("super-secret-token");
    assert!(!format!("{s:?}").contains("super-secret"));
    let tokens: api::Tokens = serde_json::from_value(json!({
        "access_token": "super-secret-access", "refresh_token": "super-secret-refresh",
        "expires_in": 1
    }))
    .unwrap();
    let text = format!("{tokens:?}");
    assert!(!text.contains("super-secret"), "{text}");
}

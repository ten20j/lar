//! Card PH: the phone layout, dark mode and the home-screen icon (D121, D122).
#![cfg(all(feature = "ui", feature = "testing"))]

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, router};
use lar_core::MemoryKv;
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "test-token";

async fn get(hub: Arc<FakeHub>, path: &str) -> (StatusCode, Vec<u8>) {
    let app = router(ApiState {
        hub,
        auth: Auth::new(Arc::new(MemoryKv::default()), TOKEN.into()),
    });
    let mut req = Request::builder()
        .uri(path)
        .header("host", "lar.local:8123")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let body = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    (status, body.to_vec())
}

async fn text(path: &str) -> String {
    let (status, body) = get(Arc::new(FakeHub::new()), path).await;
    assert_eq!(status, StatusCode::OK, "{path}");
    String::from_utf8(body).unwrap()
}

#[tokio::test]
async fn the_manifest_is_valid_json_with_the_required_fields() {
    let m: Value = serde_json::from_str(&text("/ui/manifest.webmanifest").await).unwrap();
    assert_eq!(m["name"], "Lar");
    assert_eq!(m["start_url"], "/ui/");
    assert_eq!(m["display"], "standalone");
    let icons = m["icons"].as_array().unwrap();
    assert!(icons.len() >= 2);
    let srcs: Vec<&str> = icons.iter().map(|i| i["src"].as_str().unwrap()).collect();
    assert!(srcs.contains(&"/ui/icon.png") && srcs.contains(&"/ui/icon.svg"));
}

#[tokio::test]
async fn the_png_icon_is_180_by_180() {
    let (status, png) = get(Arc::new(FakeHub::new()), "/ui/icon.png").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 180);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 180);
}

/// The text between the braces of each `:root { … }` block, in order.
fn root_blocks(css: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut rest = css;
    while let Some(i) = rest.find(":root") {
        let after = &rest[i..];
        let open = after.find('{').unwrap();
        let close = after.find('}').unwrap();
        blocks.push(&after[open + 1..close]);
        rest = &after[close..];
    }
    blocks
}

fn property_names(block: &str) -> BTreeSet<String> {
    block
        .split(';')
        .filter_map(|decl| decl.split_once(':'))
        .map(|(name, _)| name.trim())
        .filter(|name| name.starts_with("--"))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn dark_mode_redefines_every_property_the_light_block_defines() {
    let css = text("/ui/style.css").await;
    let blocks = root_blocks(&css);
    assert_eq!(blocks.len(), 2, "base.css has two :root blocks");
    let (light, dark) = (property_names(blocks[0]), property_names(blocks[1]));
    assert!(light.len() >= 26, "{light:?}");
    assert!(light.contains("--disarm-fg") && light.contains("--s7"));
    assert_eq!(light, dark);
    assert!(css.contains("@media (prefers-color-scheme: dark)"));
    assert!(blocks[0].contains("color-scheme: light dark"));
}

#[tokio::test]
async fn no_literal_colour_outside_the_two_root_blocks() {
    let css = text("/ui/style.css").await;
    let mut rest = css.as_str();
    let mut outside = String::new();
    while let Some(i) = rest.find(":root") {
        outside.push_str(&rest[..i]);
        let after = &rest[i..];
        rest = &after[after.find('}').unwrap() + 1..];
    }
    outside.push_str(rest);
    // Comments may quote colours; leave them out.
    let mut code = String::new();
    let mut s = outside.as_str();
    while let Some(i) = s.find("/*") {
        code.push_str(&s[..i]);
        s = &s[s.find("*/").map_or(s.len(), |j| j + 2)..];
    }
    code.push_str(s);
    for bad in ["#", "rgb(", "rgba(", "hsl(", "hsla("] {
        assert!(!code.contains(bad), "literal colour {bad:?} outside :root");
    }
}

#[tokio::test]
async fn the_page_head_has_a_light_and_a_dark_theme_colour() {
    let body = text("/ui/").await;
    assert!(body.contains(r#"name="theme-color" content="#));
    assert!(body.contains(r#"media="(prefers-color-scheme: light)""#));
    assert!(body.contains(r#"media="(prefers-color-scheme: dark)""#));
}

#[tokio::test]
async fn presence_hides_the_mac_and_connection_columns_on_a_phone() {
    let hub = Arc::new(FakeHub::new());
    hub.script_call(
        "deco",
        "clients",
        Ok(json!({
            "updated": "2026-11-11T23:40:00Z",
            "units": [{"mac": "aa:aa:aa:aa:aa:01", "name": "Living room", "ip": "192.168.68.1",
                       "main": true, "model": "X55", "firmware": "1"}],
            "clients": [{"mac": "bb:bb:bb:bb:bb:01", "name": "Printer", "ip": "192.168.68.20",
                         "unit": "Living room", "connection": "wired", "interface": "main",
                         "online": true, "person": null}]
        })),
    );
    let (status, body) = get(hub, "/ui/presence").await;
    assert_eq!(status, StatusCode::OK);
    let body = String::from_utf8(body).unwrap();
    assert!(body.contains(r#"<th class="wide">MAC</th><th class="wide">Connection</th>"#));
    assert!(body.contains(r#"<td class="wide"><code>bb:bb:bb:bb:bb:01</code></td>"#));
    assert!(body.contains(r#"<td class="wide">wired</td>"#));
    assert!(body.contains(r#"<div class="scroll">"#));
    let css = text("/ui/style.css").await;
    assert!(css.contains("(max-width: 600px)") && css.contains(".wide { display: none; }"));
}

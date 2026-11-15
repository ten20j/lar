//! The asset routes (`/ui/app.js`, `/ui/icon.png`, `/ui/icon.svg`, `/ui/manifest.webmanifest`,
//! `/ui/style.css`) answer without a login, and the nav lists the new pages.
#![cfg(all(feature = "ui", feature = "testing"))]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, router};
use lar_core::MemoryKv;
use tower::ServiceExt;

fn signed_out_router() -> Router {
    router(ApiState {
        hub: Arc::new(FakeHub::new()),
        auth: Auth::new(Arc::new(MemoryKv::default()), "test-token".into()),
    })
}

async fn get(path: &str) -> (StatusCode, String, Vec<u8>, Option<String>) {
    let mut req = Request::builder()
        .uri(path)
        .header("host", "lar.local:8123")
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    let resp = signed_out_router().oneshot(req).await.unwrap();
    let status = resp.status();
    let content_type = resp
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let cache = resp
        .headers()
        .get("cache-control")
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    (status, content_type, bytes.to_vec(), cache)
}

#[tokio::test]
async fn assets_need_no_login() {
    for (path, content_type) in [
        ("/ui/style.css", "text/css; charset=utf-8"),
        ("/ui/app.js", "text/javascript; charset=utf-8"),
        ("/ui/icon.png", "image/png"),
        ("/ui/icon.svg", "image/svg+xml"),
        ("/ui/manifest.webmanifest", "application/manifest+json"),
    ] {
        let (status, ct, body, _) = get(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(ct, content_type, "{path}");
        assert!(!body.is_empty(), "{path}");
    }
}

#[tokio::test]
async fn the_script_is_never_cached_and_the_icon_is_a_png() {
    let (_, _, _, cache) = get("/ui/app.js").await;
    assert_eq!(cache.as_deref(), Some("no-cache"));
    let (_, _, png, _) = get("/ui/icon.png").await;
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png[16..24], &[0, 0, 0, 180, 0, 0, 0, 180], "180 by 180");
}

#[tokio::test]
async fn pages_still_need_a_login() {
    for path in ["/ui/", "/ui/system"] {
        let (status, _, _, _) = get(path).await;
        assert_eq!(status, StatusCode::SEE_OTHER, "{path}");
    }
}

//! The `/ui/presence` page through the real router (F0 checks the route; card UI extends this).
#![cfg(all(feature = "ui", feature = "testing"))]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, router};
use lar_core::MemoryKv;
use tower::ServiceExt;

const TOKEN: &str = "test-token";

#[tokio::test]
async fn the_presence_page_answers_200_with_the_api_token() {
    let app = router(ApiState {
        hub: Arc::new(FakeHub::new()),
        auth: Auth::new(Arc::new(MemoryKv::default()), TOKEN.into()),
    });
    let mut req = Request::builder()
        .uri("/ui/presence")
        .header("host", "lar.local:8123")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
    ));
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    assert!(
        String::from_utf8_lossy(&body).contains("Who's home")
            || String::from_utf8_lossy(&body).contains("Who&#x27;s home")
    );
}

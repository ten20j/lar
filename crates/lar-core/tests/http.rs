//! Tests for the shared HTTP client. Live network tests are `#[ignore]`.

use lar_core::http::{HttpOptions, client, install_crypto_provider};

#[test]
fn client_builds_with_defaults() {
    // Needs the platform verifier to find roots; macOS/Linux dev machines have them.
    client(&HttpOptions::default()).expect("default client should build");
}

#[cfg(feature = "webpki-roots")]
#[test]
fn client_builds_with_webpki_roots() {
    let opts = HttpOptions {
        roots: lar_core::http::Roots::Webpki,
        ..HttpOptions::default()
    };
    client(&opts).expect("webpki client should build");
}

#[test]
fn install_twice_is_fine() {
    install_crypto_provider();
    install_crypto_provider();
    assert!(rustls::crypto::CryptoProvider::get_default().is_some());
}

#[tokio::test]
#[ignore = "needs network"]
async fn https_get_live() {
    let c = client(&HttpOptions::default()).expect("client");
    let resp = c
        .get("https://ntfy.sh/v1/health")
        .send()
        .await
        .expect("request");
    assert!(resp.status().is_success());
    let body = resp.text().await.expect("body");
    assert!(body.contains("healthy"), "unexpected body: {body}");
}

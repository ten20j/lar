//! The mock starts on an ephemeral port and names the right URL prefixes (F0b).

#[tokio::test]
async fn starts_on_port_zero_and_names_prefixes() {
    let cloud = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    assert_ne!(cloud.addr.port(), 0);
    let at = cloud.addr;
    assert_eq!(cloud.base("thinq"), format!("http://{at}/thinq"));
    assert_eq!(
        cloud.base("home_connect"),
        format!("http://{at}/home_connect")
    );
    assert_eq!(cloud.base("pushover"), format!("http://{at}/pushover"));
    tokio::time::timeout(std::time::Duration::from_secs(2), cloud.stop())
        .await
        .expect("stops promptly");
}

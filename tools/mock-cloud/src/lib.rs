//! Mock Home Connect, LG ThinQ and Pushover servers for Lar's tests and CI.
//!
//! One listener serves all three under `/home_connect`, `/thinq` and `/pushover`, so a test
//! points each plugin's `api_base` at [`MockCloud::base`]. Each service lives in its own module
//! with a `Handle` for test hooks; cards HA, L and P fill the modules in.

pub mod home_connect;
pub mod pushover;
pub mod thinq;

use std::net::SocketAddr;

use axum::Router;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// A running mock server and the handles that steer it.
pub struct MockCloud {
    /// The address actually bound (useful with port 0).
    pub addr: SocketAddr,
    /// Test hooks for the Home Connect mock.
    pub home_connect: home_connect::Handle,
    /// Test hooks for the ThinQ mock.
    pub thinq: thinq::Handle,
    /// Test hooks for the Pushover mock.
    pub pushover: pushover::Handle,
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

/// Serves the three mocks under /home_connect, /thinq and /pushover on one port.
pub async fn start(listen: SocketAddr) -> std::io::Result<MockCloud> {
    let home_connect = home_connect::Handle::default();
    let thinq = thinq::Handle::default();
    let pushover = pushover::Handle::default();
    let app = Router::new()
        .nest("/home_connect", home_connect::router(home_connect.clone()))
        .nest("/thinq", thinq::router(thinq.clone()))
        .nest("/pushover", pushover::router(pushover.clone()));
    let listener = TcpListener::bind(listen).await?;
    let addr = listener.local_addr()?;
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let task = tokio::spawn(async move {
        let result = axum::serve(listener, app)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await;
        // Nothing can act on a serve error here; the caller only sees the task end.
        drop(result);
    });
    Ok(MockCloud {
        addr,
        home_connect,
        thinq,
        pushover,
        cancel,
        task,
    })
}

impl MockCloud {
    /// The base URL of one service, for example `base("thinq")` is `http://<addr>/thinq`.
    pub fn base(&self, service: &str) -> String {
        format!("http://{}/{service}", self.addr)
    }

    /// Stops serving and waits for the server task to end.
    pub async fn stop(self) {
        self.cancel.cancel();
        // A panicked server task has nothing more to report than "stopped".
        drop(self.task.await);
    }
}

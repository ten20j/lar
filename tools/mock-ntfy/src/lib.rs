//! A tiny ntfy server for tests and CI.
//!
//! It speaks the small part of ntfy's HTTP API that Lar uses: JSON publishes at `POST /` and the
//! `GET /{topic}/json` event stream (`open`, `keepalive` and `message` events, with `since`).
//! Test hooks can list publishes, drop every stream, go silent and fail publishes.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

#[cfg(test)]
mod tests;

/// One `GET /{topic}/json` request the server has received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamRequest {
    /// The topic in the path.
    pub topic: String,
    /// The `since` query parameter, if given.
    pub since: Option<String>,
}

struct StoredMessage {
    topic: String,
    id: String,
    line: String,
}

struct Subscriber {
    topic: String,
    tx: mpsc::UnboundedSender<String>,
}

#[derive(Default)]
struct Inner {
    messages: Vec<StoredMessage>,
    publishes: Vec<Value>,
    requests: Vec<StreamRequest>,
    subscribers: Vec<Subscriber>,
}

struct Shared {
    inner: Mutex<Inner>,
    next_id: AtomicU64,
    silent: AtomicBool,
    fail_publish: AtomicBool,
    keepalive: Duration,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking test thread must not hide what was recorded.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fresh_id(&self, prefix: &str) -> String {
        format!(
            "{prefix}{:09}",
            self.next_id.fetch_add(1, Ordering::Relaxed)
        )
    }

    /// Stores a message line and delivers it to the topic's live streams.
    fn deliver(&self, topic: &str, id: String, line: String) {
        let silent = self.silent.load(Ordering::Relaxed);
        let mut inner = self.lock();
        inner.subscribers.retain(|s| !s.tx.is_closed());
        if !silent {
            for s in inner.subscribers.iter().filter(|s| s.topic == topic) {
                // A closed receiver is pruned on the next delivery.
                let _ = s.tx.send(line.clone());
            }
        }
        inner.messages.push(StoredMessage {
            topic: topic.to_string(),
            id,
            line,
        });
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn event_line(id: &str, event: &str, topic: &str) -> String {
    format!(
        "{}\n",
        json!({"id": id, "time": unix_now(), "event": event, "topic": topic})
    )
}

/// The running mock server. Dropping it stops the server and ends every stream.
pub struct MockNtfy {
    addr: SocketAddr,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl MockNtfy {
    /// Starts listening on `addr`; streams get a keepalive every `keepalive`.
    pub async fn start(addr: SocketAddr, keepalive: Duration) -> io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner::default()),
            next_id: AtomicU64::new(1),
            silent: AtomicBool::new(false),
            fail_publish: AtomicBool::new(false),
            keepalive: keepalive.max(Duration::from_millis(1)),
        });
        let app = Router::new()
            .route("/", post(publish))
            .route("/{topic}/json", get(subscribe))
            .with_state(shared.clone());
        let task = tokio::spawn(async move {
            // The task is aborted on drop; an accept error ends the server, and tests notice
            // that through failed requests.
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self { addr, shared, task })
    }

    /// Starts on `127.0.0.1` with an OS-chosen port; see [`MockNtfy::addr`].
    pub async fn start_local(keepalive: Duration) -> io::Result<Self> {
        Self::start(SocketAddr::from(([127, 0, 0, 1], 0)), keepalive).await
    }

    /// The address the server is bound to.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The base URL to use as ntfy's `server`, for example `http://127.0.0.1:41234`.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Every JSON body received at `POST /`, in order, including ones answered with 500.
    pub fn publishes(&self) -> Vec<Value> {
        self.shared.lock().publishes.clone()
    }

    /// Every stream request received so far, in order.
    pub fn stream_requests(&self) -> Vec<StreamRequest> {
        self.shared.lock().requests.clone()
    }

    /// How many streams are connected right now.
    pub fn open_streams(&self) -> usize {
        let mut inner = self.shared.lock();
        inner.subscribers.retain(|s| !s.tx.is_closed());
        inner.subscribers.len()
    }

    /// Adds a message to `topic` as if it was published, and returns its id.
    pub fn push(&self, topic: &str, message: &str) -> String {
        let id = self.shared.fresh_id("msg");
        let line = format!(
            "{}\n",
            json!({
                "id": id, "time": unix_now(), "event": "message",
                "topic": topic, "message": message,
            })
        );
        self.shared.deliver(topic, id.clone(), line);
        id
    }

    /// Sends `line` verbatim (plus a newline) to `topic`'s live streams, for malformed-line
    /// tests. It is not stored, so `since` replay never repeats it.
    pub fn send_raw_line(&self, topic: &str, line: &str) {
        if self.shared.silent.load(Ordering::Relaxed) {
            return;
        }
        let inner = self.shared.lock();
        for s in inner.subscribers.iter().filter(|s| s.topic == topic) {
            let _ = s.tx.send(format!("{line}\n"));
        }
    }

    /// Ends every open stream cleanly; clients may reconnect straight away.
    pub fn drop_streams(&self) {
        self.shared.lock().subscribers.clear();
    }

    /// While true, streams stay open but send nothing (no `open`, keepalives or messages).
    /// Messages are still stored for `since` replay.
    pub fn set_silent(&self, silent: bool) {
        self.shared.silent.store(silent, Ordering::Relaxed);
    }

    /// While true, `POST /` answers 500.
    pub fn set_publish_failure(&self, fail: bool) {
        self.shared.fail_publish.store(fail, Ordering::Relaxed);
    }
}

impl Drop for MockNtfy {
    fn drop(&mut self) {
        self.task.abort();
        // Aborting the accept loop leaves connection tasks alive; closing the channels ends them.
        self.shared.lock().subscribers.clear();
    }
}

fn error_response(status: StatusCode, code: u32, error: &str) -> Response {
    let body = json!({"code": code, "http": status.as_u16(), "error": error});
    (status, axum::Json(body)).into_response()
}

async fn publish(State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    let parsed: Result<Value, _> = serde_json::from_slice(&body);
    let Ok(value) = parsed else {
        return error_response(StatusCode::BAD_REQUEST, 40001, "invalid JSON");
    };
    shared.lock().publishes.push(value.clone());
    if shared.fail_publish.load(Ordering::Relaxed) {
        return error_response(StatusCode::INTERNAL_SERVER_ERROR, 50001, "mock failure");
    }
    let Some(topic) = value.get("topic").and_then(Value::as_str) else {
        return error_response(StatusCode::BAD_REQUEST, 40002, "topic missing");
    };
    let id = shared.fresh_id("msg");
    let mut msg = json!({
        "id": id, "time": unix_now(), "event": "message", "topic": topic,
        "message": value.get("message").and_then(Value::as_str).unwrap_or(""),
    });
    for key in ["title", "priority", "tags"] {
        if let (Some(v), Some(obj)) = (value.get(key), msg.as_object_mut()) {
            obj.insert(key.to_string(), v.clone());
        }
    }
    shared.deliver(topic, id, format!("{msg}\n"));
    axum::Json(msg).into_response()
}

fn query_param(uri: &Uri, key: &str) -> Option<String> {
    uri.query()?
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_string())
}

struct StreamState {
    rx: mpsc::UnboundedReceiver<String>,
    ticker: tokio::time::Interval,
    backlog: VecDeque<String>,
    shared: Arc<Shared>,
}

async fn subscribe(
    State(shared): State<Arc<Shared>>,
    Path(topic): Path<String>,
    uri: Uri,
) -> Response {
    let since = query_param(&uri, "since");
    let (tx, rx) = mpsc::unbounded_channel();
    let mut backlog = VecDeque::new();
    {
        // Register and replay under one lock so no message falls between the two.
        let mut inner = shared.lock();
        inner.requests.push(StreamRequest {
            topic: topic.clone(),
            since: since.clone(),
        });
        if !shared.silent.load(Ordering::Relaxed) {
            backlog.push_back(event_line(&shared.fresh_id("open"), "open", &topic));
            let in_topic = inner.messages.iter().filter(|m| m.topic == topic);
            match since.as_deref() {
                None => {}
                Some("all") => backlog.extend(in_topic.map(|m| m.line.clone())),
                Some(id) => {
                    // An unknown id replays everything cached, as real ntfy does.
                    let all: Vec<&StoredMessage> = in_topic.collect();
                    let start = all.iter().position(|m| m.id == id).map_or(0, |i| i + 1);
                    backlog.extend(all[start..].iter().map(|m| m.line.clone()));
                }
            }
        }
        inner.subscribers.push(Subscriber {
            topic: topic.clone(),
            tx,
        });
    }
    let start = tokio::time::Instant::now() + shared.keepalive;
    let state = StreamState {
        rx,
        ticker: tokio::time::interval_at(start, shared.keepalive),
        backlog,
        shared,
    };
    let stream = futures_util::stream::unfold(state, move |mut st| {
        let topic = topic.clone();
        async move {
            if let Some(line) = st.backlog.pop_front() {
                return Some((Ok::<_, Infallible>(line), st));
            }
            loop {
                tokio::select! {
                    msg = st.rx.recv() => {
                        // None means drop_streams() or shutdown closed the channel.
                        return msg.map(|line| (Ok(line), st));
                    }
                    _ = st.ticker.tick() => {
                        if !st.shared.silent.load(Ordering::Relaxed) {
                            let id = st.shared.fresh_id("ka");
                            return Some((Ok(event_line(&id, "keepalive", &topic)), st));
                        }
                    }
                }
            }
        }
    });
    let mut resp = Response::new(Body::from_stream(stream));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson"),
    );
    resp
}

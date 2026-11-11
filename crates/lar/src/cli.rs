//! The commands that talk to a running hub over its API (Phase 1 plan sections 5.7, 5.9, 5.10).
//!
//! Exit codes for `run` and `call`: 0 on success (`Ok`, `Stopped` or `ConditionsFalse`), 1 when the
//! run or call failed, 2 when Lar can't be reached or rejects the token.
//!
//! The API's `listen` address comes from `lar_config::load`, which checks the whole config
//! directory, so a broken automation file also stops `lar status`; that is deliberate, since
//! `lar check` is the place to fix it.

use std::fmt::Write as _;
use std::io::BufRead;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lar_plugin_api::{RunOutcome, RunRecord, StepResult};
use serde_json::{Map, Value};

use crate::{ClientArgs, ServiceAction, StatsArg};

/// Why a command stopped; the variant picks the exit code.
#[derive(Debug)]
enum Fail {
    /// The command ran and the hub said no (exit 1).
    Failed(String),
    /// Lar can't be reached, or rejects the token (exit 2).
    Unreachable(String),
}

impl Fail {
    fn code(&self) -> u8 {
        match self {
            Fail::Failed(_) => 1,
            Fail::Unreachable(_) => 2,
        }
    }

    fn message(&self) -> &str {
        match self {
            Fail::Failed(m) | Fail::Unreachable(m) => m,
        }
    }
}

fn finish(result: Result<(), Fail>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(fail) => {
            eprintln!("error: {}", fail.message());
            ExitCode::from(fail.code())
        }
    }
}

/// Where the hub is and how to talk to it.
struct Hub {
    base: String,
    token: String,
    http: reqwest::Client,
}

/// The address a client dials for a `listen` address: unspecified (`0.0.0.0`, `::`) means loopback.
fn dial_address(listen: SocketAddr) -> SocketAddr {
    if listen.ip().is_unspecified() {
        let ip = match listen.ip() {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
        };
        SocketAddr::new(ip, listen.port())
    } else {
        listen
    }
}

fn config_dir(client: &ClientArgs) -> Result<PathBuf, Fail> {
    client.config_dir().ok_or_else(|| {
        Fail::Failed("no config directory: pass --config <dir> or set LAR_CONFIG".into())
    })
}

fn connect(client: &ClientArgs) -> Result<Hub, Fail> {
    let dir = config_dir(client)?;
    let config = lar_config::load(&dir).map_err(|errors| {
        Fail::Failed(format!(
            "cannot read the config in {}: {errors}",
            dir.display()
        ))
    })?;
    let token_path = dir.join("api-token");
    let token = std::fs::read_to_string(&token_path).map_err(|e| {
        Fail::Failed(format!(
            "cannot read {} (has `lar serve` run once?): {e}",
            token_path.display()
        ))
    })?;
    let http = lar_core::http::client(&lar_core::http::HttpOptions::default())
        .map_err(|e| Fail::Failed(e.to_string()))?;
    Ok(Hub {
        base: format!("http://{}", dial_address(config.lar.api.listen)),
        token: token.trim().to_owned(),
        http,
    })
}

/// A reply the hub gave: status and body text.
struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    /// The `message` of an error body, else the body itself.
    fn error_text(&self) -> String {
        let from_json = serde_json::from_str::<Value>(&self.body)
            .ok()
            .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned));
        let text = from_json.unwrap_or_else(|| self.body.trim().to_owned());
        if text.is_empty() {
            format!("HTTP {}", self.status)
        } else {
            format!("HTTP {}: {text}", self.status)
        }
    }

    /// Turns a non-2xx reply into the matching failure.
    fn ok(self) -> Result<String, Fail> {
        match self.status {
            200..=299 => Ok(self.body),
            401 | 403 => Err(Fail::Unreachable(format!(
                "Lar rejected the API token ({}); check <config>/api-token",
                self.error_text()
            ))),
            _ => Err(Fail::Failed(self.error_text())),
        }
    }
}

impl Hub {
    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Reply, Fail> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|e| {
            Fail::Unreachable(format!(
                "cannot reach Lar at {}: {}",
                self.base,
                e.without_url()
            ))
        })?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(|e| {
            Fail::Unreachable(format!("lost the connection to Lar: {}", e.without_url()))
        })?;
        Ok(Reply { status, body })
    }

    async fn get_json(&self, path: &str) -> Result<Value, Fail> {
        let body = self.send(reqwest::Method::GET, path, None).await?.ok()?;
        serde_json::from_str(&body).map_err(|e| Fail::Failed(format!("unexpected reply: {e}")))
    }
}

/// Runs `work` on a small current-thread runtime, as the hub itself does.
fn block_on<F: std::future::Future<Output = Result<(), Fail>>>(work: F) -> Result<(), Fail> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Fail::Failed(format!("cannot start the async runtime: {e}")))?;
    runtime.block_on(work)
}

/// `lar run <automation_id>`: waits for the run and prints the outcome and trace.
pub fn run(client: &ClientArgs, automation_id: &str) -> ExitCode {
    finish(connect(client).and_then(|hub| block_on(run_inner(hub, automation_id))))
}

async fn run_inner(hub: Hub, id: &str) -> Result<(), Fail> {
    // No timeout: a midnight run can take minutes.
    let path = format!("/api/lar/automations/{}/run", encode_segment(id));
    let body = hub.send(reqwest::Method::POST, &path, None).await?.ok()?;
    let record: RunRecord =
        serde_json::from_str(&body).map_err(|e| Fail::Failed(format!("unexpected reply: {e}")))?;
    print!("{}", format_run(&record));
    if is_success(&record.outcome) {
        Ok(())
    } else {
        Err(Fail::Failed(format!(
            "the run {}",
            outcome_text(&record.outcome)
        )))
    }
}

fn is_success(outcome: &RunOutcome) -> bool {
    matches!(
        outcome,
        RunOutcome::Ok | RunOutcome::Stopped(_) | RunOutcome::ConditionsFalse
    )
}

/// Percent-encodes one URL path segment.
fn encode_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn outcome_text(outcome: &RunOutcome) -> String {
    match outcome {
        RunOutcome::Ok => "ok".into(),
        RunOutcome::Stopped(r) => format!("stopped: {r}"),
        RunOutcome::Failed(r) => format!("failed: {r}"),
        RunOutcome::Missed(r) => format!("missed: {r}"),
        RunOutcome::Cancelled(r) => format!("cancelled: {r}"),
        RunOutcome::ConditionsFalse => "conditions false".into(),
    }
}

fn result_text(result: &StepResult) -> String {
    match result {
        StepResult::Ok => "ok".into(),
        StepResult::Skipped => "skipped".into(),
        StepResult::ErrorContinued(e) => format!("error (continued): {e}"),
        StepResult::Failed(e) => format!("failed: {e}"),
    }
}

/// The header, one line per trace step, then the outcome.
fn format_run(record: &RunRecord) -> String {
    let mut out = String::new();
    let name = match &record.alias {
        Some(alias) => format!("{} ({alias})", record.automation),
        None => record.automation.clone(),
    };
    let _ = writeln!(out, "run {} of {name}", record.id);
    let _ = writeln!(out, "trigger {}", record.trigger);
    let _ = writeln!(
        out,
        "started {}  finished {}",
        record.started, record.finished
    );
    let _ = writeln!(out, "path  kind  duration  result  summary");
    for step in &record.steps {
        let _ = writeln!(
            out,
            "{}  {}  {}ms  {}  {}",
            step.path,
            step.kind,
            step.duration_ms,
            result_text(&step.result),
            step.summary
        );
    }
    let _ = writeln!(out, "outcome: {}", outcome_text(&record.outcome));
    out
}

/// `lar call <domain.name> [--target <entity_id>]... [--data <json>]`: prints the response JSON.
pub fn call(client: &ClientArgs, action: &str, targets: &[String], data: Option<&str>) -> ExitCode {
    let result = build_call(action, targets, data).and_then(|(path, body)| {
        let hub = connect(client)?;
        block_on(call_inner(hub, path, body))
    });
    finish(result)
}

/// The route and body for an action call. Bad input is a failure (exit 1) before any connection.
fn build_call(
    action: &str,
    targets: &[String],
    data: Option<&str>,
) -> Result<(String, Value), Fail> {
    let (domain, name) = action
        .split_once('.')
        .filter(|(d, n)| !d.is_empty() && !n.is_empty())
        .ok_or_else(|| Fail::Failed(format!("`{action}` is not `domain.name`")))?;
    let mut body: Map<String, Value> = match data {
        None => Map::new(),
        Some(text) => match serde_json::from_str(text) {
            Ok(Value::Object(map)) => map,
            Ok(_) => return Err(Fail::Failed("--data must be a JSON object".into())),
            Err(e) => return Err(Fail::Failed(format!("--data is not valid JSON: {e}"))),
        },
    };
    match targets {
        [] => {}
        [one] => {
            body.insert("entity_id".into(), Value::String(one.clone()));
        }
        many => {
            body.insert(
                "entity_id".into(),
                Value::Array(many.iter().cloned().map(Value::String).collect()),
            );
        }
    }
    let path = format!(
        "/api/services/{}/{}?return_response",
        encode_segment(domain),
        encode_segment(name)
    );
    Ok((path, Value::Object(body)))
}

async fn call_inner(hub: Hub, path: String, body: Value) -> Result<(), Fail> {
    let reply = hub
        .send(reqwest::Method::POST, &path, Some(&body))
        .await?
        .ok()?;
    match serde_json::from_str::<Value>(&reply).and_then(|v| serde_json::to_string_pretty(&v)) {
        Ok(pretty) => println!("{pretty}"),
        Err(_) => println!("{reply}"),
    }
    Ok(())
}

/// `lar presence [--clients] [--json]`: who is home (card CL builds it).
pub fn presence(_client: &ClientArgs, _clients: bool, _json: bool) -> ExitCode {
    eprintln!("lar presence is not built yet");
    ExitCode::FAILURE
}

/// `lar states [prefix] [--attributes]`: entity states from the running hub.
pub fn states(client: &ClientArgs, prefix: Option<&str>, attributes: bool) -> ExitCode {
    finish(connect(client).and_then(|hub| block_on(states_inner(hub, prefix, attributes))))
}

async fn states_inner(hub: Hub, prefix: Option<&str>, attributes: bool) -> Result<(), Fail> {
    let all = hub.get_json("/api/states").await?;
    let matches = filter_states(&all, prefix);
    if matches.is_empty() {
        return Err(Fail::Failed(format!(
            "no entity matches {}",
            prefix.unwrap_or("")
        )));
    }
    // One match is almost always a lookup of its details.
    let with_attributes = attributes || matches.len() == 1;
    print!(
        "{}",
        format_states(&matches, with_attributes, &jiff::tz::TimeZone::system())
    );
    Ok(())
}

/// The states whose entity id, or object id, starts with `prefix`, sorted by id.
fn filter_states<'a>(all: &'a Value, prefix: Option<&str>) -> Vec<&'a Value> {
    let prefix = prefix.unwrap_or("");
    let mut matches: Vec<&Value> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| {
            let id = text(s, "entity_id").unwrap_or("");
            let object_id = id.split_once('.').map_or(id, |(_, o)| o);
            id.starts_with(prefix) || object_id.starts_with(prefix)
        })
        .collect();
    matches.sort_by_key(|s| text(s, "entity_id").unwrap_or(""));
    matches
}

/// Aligned columns (entity, state, last changed), each entity's attributes below it if asked.
fn format_states(matches: &[&Value], attributes: bool, tz: &jiff::tz::TimeZone) -> String {
    let id_width = matches
        .iter()
        .map(|s| text(s, "entity_id").unwrap_or("").chars().count())
        .max()
        .unwrap_or(0);
    let state_width = matches
        .iter()
        .map(|s| text(s, "state").unwrap_or("").chars().count())
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for s in matches {
        let raw = text(s, "last_changed").unwrap_or("");
        let changed = match raw.parse::<jiff::Timestamp>() {
            Ok(t) => t
                .to_zoned(tz.clone())
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string(),
            Err(_) => raw.to_owned(),
        };
        let _ = writeln!(
            out,
            "{:id_width$}  {:state_width$}  {changed}",
            text(s, "entity_id").unwrap_or(""),
            text(s, "state").unwrap_or(""),
        );
        if attributes {
            let attrs = s.get("attributes").cloned().unwrap_or(Value::Null);
            let pretty = serde_json::to_string_pretty(&attrs).unwrap_or_default();
            for line in pretty.lines() {
                let _ = writeln!(out, "    {line}");
            }
        }
    }
    out
}

/// `lar status`: plugins, automations and the entity count.
pub fn status(client: &ClientArgs) -> ExitCode {
    finish(connect(client).and_then(|hub| block_on(status_inner(hub))))
}

async fn status_inner(hub: Hub) -> Result<(), Fail> {
    let plugins = hub.get_json("/api/lar/plugins").await?;
    let automations = hub.get_json("/api/lar/automations").await?;
    let states = hub.get_json("/api/states").await?;
    print!("{}", format_status(&plugins, &automations, &states));
    Ok(())
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn health_text(plugin: &Value) -> String {
    let Some(health) = plugin.get("health").filter(|h| !h.is_null()) else {
        return "not running".into();
    };
    let status = text(health, "status").unwrap_or("unknown");
    match text(health, "reason") {
        Some(reason) => format!("{status}: {reason}"),
        None => status.into(),
    }
}

fn format_status(plugins: &Value, automations: &Value, states: &Value) -> String {
    let empty = Vec::new();
    let mut out = String::from("Plugins\n");
    for p in plugins.as_array().unwrap_or(&empty) {
        let domain = text(p, "domain").unwrap_or("?");
        if p.get("configured").and_then(Value::as_bool) == Some(false) {
            let _ = writeln!(out, "  {domain}  not configured");
        } else {
            let _ = writeln!(out, "  {domain}  {}", health_text(p));
        }
    }
    out.push_str("Automations\n");
    for a in automations.as_array().unwrap_or(&empty) {
        let id = text(a, "id").unwrap_or("?");
        let next = text(a, "next_fire").unwrap_or("none");
        let last = match a.get("last_run").filter(|l| !l.is_null()) {
            Some(run) => {
                let outcome = run.get("outcome").cloned().unwrap_or(Value::Null);
                let kind = text(&outcome, "kind").unwrap_or("?");
                format!("{} {kind}", text(run, "started").unwrap_or("?"))
            }
            None => "never".into(),
        };
        let _ = writeln!(out, "  {id}  next {next}  last {last}");
    }
    let _ = writeln!(out, "Entities: {}", states.as_array().map_or(0, Vec::len));
    out
}

/// `lar password`: reads one line from stdin and sets the UI password.
pub fn password(client: &ClientArgs) -> ExitCode {
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    let result = read
        .map_err(|e| Fail::Failed(format!("cannot read the password from stdin: {e}")))
        .and_then(|_| {
            let password = line.trim_end_matches(['\r', '\n']).to_owned();
            if password.is_empty() {
                return Err(Fail::Failed("no password given on stdin".into()));
            }
            let hub = connect(client)?;
            block_on(async move {
                let body = serde_json::json!({ "password": password });
                hub.send(reqwest::Method::POST, "/api/lar/password", Some(&body))
                    .await?
                    .ok()?;
                println!("Password set.");
                Ok(())
            })
        });
    finish(result)
}

/// Runs real programs for `lar-platform`, folding stderr into the output.
struct SystemRunner;

impl lar_platform::Runner for SystemRunner {
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<(i32, String)> {
        let output = std::process::Command::new(program).args(args).output()?;
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        Ok((output.status.code().unwrap_or(-1), text))
    }
}

/// Where `lar serve --log-file` writes under the service: the macOS log folder, else the config.
fn log_file_path(home: &Path, config_dir: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Logs/Lar/lar.log")
    } else {
        config_dir.join("lar.log")
    }
}

/// `lar service install|uninstall|status`, through `lar-platform`.
pub fn service(client: &ClientArgs, action: ServiceAction) -> ExitCode {
    finish(service_inner(client, action))
}

fn service_inner(client: &ClientArgs, action: ServiceAction) -> Result<(), Fail> {
    let platform = |e: lar_platform::PlatformError| Fail::Failed(e.to_string());
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| Fail::Failed("HOME is not set".into()))?;
    match action {
        ServiceAction::Install => {
            let dir = config_dir(client)?;
            let config_dir = std::path::absolute(&dir)
                .map_err(|e| Fail::Failed(format!("bad config path {}: {e}", dir.display())))?;
            let exe = std::env::current_exe()
                .map_err(|e| Fail::Failed(format!("cannot find the lar binary: {e}")))?;
            let spec = lar_platform::ServiceSpec {
                log_file: log_file_path(&home, &config_dir),
                exe,
                config_dir,
            };
            let file = lar_platform::install(&spec, &home, &SystemRunner).map_err(platform)?;
            println!("Installed {}", file.display());
            println!("Logs: {}", spec.log_file.display());
        }
        ServiceAction::Uninstall => {
            lar_platform::uninstall(&home, &SystemRunner).map_err(platform)?;
            println!("Service removed.");
        }
        ServiceAction::Status => {
            println!("{}", lar_platform::status(&SystemRunner).map_err(platform)?);
        }
    }
    Ok(())
}

/// `lar history`: an entity's recorded readings or statistics from the running hub
/// (Phase 3 plan section 5.12).
pub fn history(
    client: &ClientArgs,
    entity_id: &str,
    since: Option<&str>,
    until: Option<&str>,
    csv: bool,
    stats: Option<StatsArg>,
) -> ExitCode {
    let now = jiff::Timestamp::now();
    // Bad arguments are a usage error whether or not Lar is up, so they are checked first.
    let range = parse_range(since, until, now);
    finish(range.and_then(|(start, end)| {
        let hub = connect(client)?;
        block_on(history_inner(hub, entity_id, start, end, csv, stats))
    }))
}

/// The range asked for: `--since` (default 24h ago) and `--until` (default now).
fn parse_range(
    since: Option<&str>,
    until: Option<&str>,
    now: jiff::Timestamp,
) -> Result<(jiff::Timestamp, jiff::Timestamp), Fail> {
    let start = match since {
        None => now - jiff::SignedDuration::from_hours(24),
        Some(s) => parse_since(s, now)?,
    };
    let end = match until {
        None => now,
        Some(u) => u.parse::<jiff::Timestamp>().map_err(|_| {
            Fail::Failed(format!(
                "bad --until {u:?}: use an RFC 3339 time such as 2026-11-08T00:00:00Z"
            ))
        })?,
    };
    if end < start {
        return Err(Fail::Failed("--until is before --since".into()));
    }
    Ok((start, end))
}

/// `<n>m|h|d|w` ago, or an RFC 3339 time.
fn parse_since(text: &str, now: jiff::Timestamp) -> Result<jiff::Timestamp, Fail> {
    let bad = || {
        Fail::Failed(format!(
            "bad --since {text:?}: use a span such as 90m, 2h, 7d or 2w, or an RFC 3339 time such as 2026-11-08T00:00:00Z"
        ))
    };
    if let Some(unit) = text.chars().last().filter(|c| "mhdw".contains(*c)) {
        let digits = &text[..text.len() - 1];
        if let Ok(n) = digits.parse::<i64>() {
            let secs_per = match unit {
                'm' => 60,
                'h' => 3600,
                'd' => 86_400,
                _ => 604_800,
            };
            let secs = n.checked_mul(secs_per).ok_or_else(bad)?;
            // Ten years is far beyond any retention, and keeps the arithmetic in range.
            if n < 0 || secs > 10 * 366 * 86_400 {
                return Err(bad());
            }
            return Ok(now - jiff::SignedDuration::from_secs(secs));
        }
    }
    text.parse::<jiff::Timestamp>().map_err(|_| bad())
}

async fn history_inner(
    hub: Hub,
    entity_id: &str,
    start: jiff::Timestamp,
    end: jiff::Timestamp,
    csv: bool,
    stats: Option<StatsArg>,
) -> Result<(), Fail> {
    let tz = jiff::tz::TimeZone::system();
    let id = encode_segment(entity_id);
    let (from, to) = (
        encode_segment(&start.to_string()),
        encode_segment(&end.to_string()),
    );
    let out = if let Some(period) = stats {
        let period = match period {
            StatsArg::FiveMinute => "5minute",
            StatsArg::Hour => "hour",
        };
        let answer = hub
            .get_json(&format!(
                "/api/lar/statistics?statistic_id={id}&period={period}&start_time={from}&end_time={to}"
            ))
            .await?;
        let rows = answer
            .get(entity_id)
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        format_stats(rows, csv, &tz)
    } else {
        let answer = hub
            .get_json(&format!(
                "/api/history/period/{from}?filter_entity_id={id}&end_time={to}&minimal_response"
            ))
            .await?;
        let rows = answer
            .as_array()
            .and_then(|lists| lists.first())
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        format_readings(rows, csv, &tz)
    };
    match out {
        Some(text) => {
            print!("{text}");
            Ok(())
        }
        None => Err(Fail::Failed(format!(
            "no history for {entity_id} in that range"
        ))),
    }
}

/// A CSV field, quoted when it holds a comma, a quote or a line break.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// `2h 3m`, `5m` or `40s`: how long a state lasted.
fn format_span(secs: i64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

/// The table or CSV of readings, oldest first; `None` without rows.
fn format_readings(rows: &[Value], csv: bool, tz: &jiff::tz::TimeZone) -> Option<String> {
    let items: Vec<(jiff::Timestamp, &str)> = rows
        .iter()
        .filter_map(|r| Some((text(r, "last_changed")?.parse().ok()?, text(r, "state")?)))
        .collect();
    if items.is_empty() {
        return None;
    }
    let unit = rows
        .first()
        .and_then(|r| r.get("attributes"))
        .and_then(|a| text(a, "unit_of_measurement"))
        .unwrap_or("");
    let mut out = String::new();
    if csv {
        out.push_str("time,state\n");
        for (at, state) in &items {
            let _ = writeln!(out, "{at},{}", csv_field(state));
        }
        return Some(out);
    }
    let width = items
        .iter()
        .map(|(_, s)| s.chars().count() + if is_number(s) { unit_len(unit) } else { 0 })
        .max()
        .unwrap_or(0);
    for (i, (at, state)) in items.iter().enumerate() {
        let local = at.to_zoned(tz.clone()).strftime("%Y-%m-%d %H:%M:%S");
        if is_number(state) {
            let shown = if unit.is_empty() {
                (*state).to_owned()
            } else {
                format!("{state} {unit}")
            };
            let _ = writeln!(out, "{local}  {shown}");
        } else {
            let lasted = match items.get(i + 1) {
                Some((next, _)) => {
                    format!("for {}", format_span(next.as_second() - at.as_second()))
                }
                None => "still".to_owned(),
            };
            let _ = writeln!(out, "{local}  {state:width$}  {lasted}");
        }
    }
    Some(out)
}

fn is_number(s: &str) -> bool {
    s.parse::<f64>().is_ok()
}

/// The width a unit adds to a number: a space and the unit.
fn unit_len(unit: &str) -> usize {
    if unit.is_empty() {
        0
    } else {
        unit.chars().count() + 1
    }
}

/// Statistics rows (start, mean, min, max); `None` without rows.
fn format_stats(rows: &[Value], csv: bool, tz: &jiff::tz::TimeZone) -> Option<String> {
    let mut out = String::new();
    if rows.is_empty() {
        return None;
    }
    if csv {
        out.push_str("start,mean,min,max\n");
    }
    for r in rows {
        let ms = r.get("start").and_then(Value::as_i64)?;
        let at = jiff::Timestamp::from_millisecond(ms).ok()?;
        let n = |k: &str| r.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN);
        if csv {
            let _ = writeln!(out, "{at},{:.2},{:.2},{:.2}", n("mean"), n("min"), n("max"));
        } else {
            let local = at.to_zoned(tz.clone()).strftime("%Y-%m-%d %H:%M:%S");
            let _ = writeln!(
                out,
                "{local}  {:>9.2}  {:>9.2}  {:>9.2}",
                n("mean"),
                n("min"),
                n("max")
            );
        }
    }
    Some(out)
}

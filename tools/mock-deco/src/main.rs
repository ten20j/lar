//! The `mock-deco` binary:
//! `mock-deco --port N --password-env VAR --state FILE.json [--attempts N]`.
//! It prints `LISTENING <port>`, then runs until killed. The state file looks like
//! `{"units": [{"mac", "nickname", "custom_nickname", "ip", "main", "model"}],
//!   "clients": {"default": [{"mac", "name", "ip", "online", "connection_type", "interface"}]}}`;
//! the keys of `clients` are unit MACs, or `default` for the list of all clients.

use std::io::Write;
use std::net::SocketAddr;

use anyhow::{Context, bail};
use mock_deco::{MockClient, MockDeco, MockUnit};
use serde_json::Value;

const USAGE: &str =
    "usage: mock-deco --port <n> --password-env <VAR> --state <file.json> [--attempts <n>]";

fn text(v: &Value, key: &str) -> anyhow::Result<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .with_context(|| format!("`{key}` must be a string in {v}"))
}

fn parse_unit(v: &Value) -> anyhow::Result<MockUnit> {
    Ok(MockUnit {
        mac: text(v, "mac")?,
        nickname: text(v, "nickname")?,
        custom_nickname: v
            .get("custom_nickname")
            .and_then(Value::as_str)
            .map(str::to_string),
        ip: text(v, "ip")?,
        main: v.get("main").and_then(Value::as_bool).unwrap_or(false),
        model: text(v, "model")?,
    })
}

fn parse_client(v: &Value) -> anyhow::Result<MockClient> {
    Ok(MockClient {
        mac: text(v, "mac")?,
        name: text(v, "name")?,
        ip: text(v, "ip")?,
        online: v.get("online").and_then(Value::as_bool).unwrap_or(true),
        connection_type: text(v, "connection_type")?,
        interface: text(v, "interface")?,
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let mut port: Option<u16> = None;
    let mut password_env: Option<String> = None;
    let mut state: Option<String> = None;
    let mut attempts: u32 = 5;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                let v = args.next().context("--port needs a value")?;
                port = Some(v.parse().context("--port must be a number")?);
            }
            "--password-env" => {
                password_env = Some(args.next().context("--password-env needs a value")?);
            }
            "--state" => state = Some(args.next().context("--state needs a value")?),
            "--attempts" => {
                let v = args.next().context("--attempts needs a value")?;
                attempts = v.parse().context("--attempts must be a number")?;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    let (Some(port), Some(var), Some(state)) = (port, password_env, state) else {
        bail!("--port, --password-env and --state are required\n{USAGE}");
    };
    // The password comes from the environment, never from the command line.
    let password = std::env::var(&var).with_context(|| format!("${var} is not set"))?;
    let file = std::fs::read_to_string(&state).with_context(|| format!("cannot read {state}"))?;
    let json: Value =
        serde_json::from_str(&file).with_context(|| format!("{state} is not JSON"))?;

    let mock = MockDeco::start_on(
        SocketAddr::from(([127, 0, 0, 1], port)),
        &password,
        attempts,
    )
    .await
    .with_context(|| format!("cannot listen on port {port}"))?;
    if let Some(units) = json.get("units").and_then(Value::as_array) {
        mock.set_units(units.iter().map(parse_unit).collect::<Result<_, _>>()?);
    }
    if let Some(clients) = json.get("clients").and_then(Value::as_object) {
        for (unit, list) in clients {
            let list = list
                .as_array()
                .with_context(|| format!("clients.{unit} must be a list"))?;
            mock.set_clients(
                unit,
                list.iter().map(parse_client).collect::<Result<_, _>>()?,
            );
        }
    }
    // Scripts wait for this line, so flush before anything else can happen.
    println!(
        "LISTENING {}",
        mock.base().rsplit(':').next().unwrap_or("0")
    );
    std::io::stdout().flush().context("flush stdout")?;
    tokio::signal::ctrl_c().await.context("wait for ctrl-c")?;
    mock.stop().await;
    Ok(())
}

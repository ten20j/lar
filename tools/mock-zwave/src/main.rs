//! The `mock-zwave` binary: `mock-zwave --state FILE.json [--link PATH] [--chatter SECS]`.
//!
//! It opens a pseudo-terminal and prints `PTY <path>`. With `--link PATH` it makes PATH a
//! symlink to the pseudo-terminal, so a fixed config can name the port. With `--chatter` it
//! sends a plain Battery Report from the first node every N seconds. It runs until killed.
//! The state file is JSON; only `nodes` is needed, the rest has defaults:
//! `{"home_id": 3735928559, "own_node": 1, "library": "Z-Wave 7.21", "chip": [7, 0],
//!   "nodes": [{"id", "listening", "generic", "specific", "nif": [..]}],
//!   "nvm": [..bytes..], "supports_node_id_setup": true, "supports_nvm_ext": true}`.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};
use mock_zwave::{MockConfig, MockNode, MockStick};
use serde_json::Value;

const USAGE: &str = "usage: mock-zwave --state <file.json> [--link <path>] [--chatter <secs>]";

fn number(v: &Value, key: &str, default: u64) -> anyhow::Result<u64> {
    match v.get(key) {
        None => Ok(default),
        Some(n) => n
            .as_u64()
            .with_context(|| format!("`{key}` must be a non-negative integer")),
    }
}

fn byte(v: &Value, key: &str, default: u8) -> anyhow::Result<u8> {
    u8::try_from(number(v, key, u64::from(default))?)
        .with_context(|| format!("`{key}` must fit in one byte"))
}

fn bytes(v: &Value, key: &str) -> anyhow::Result<Vec<u8>> {
    let Some(list) = v.get(key) else {
        return Ok(Vec::new());
    };
    let list = list
        .as_array()
        .with_context(|| format!("`{key}` must be a list of bytes"))?;
    list.iter()
        .map(|n| {
            n.as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .with_context(|| format!("`{key}` must hold only numbers from 0 to 255"))
        })
        .collect()
}

fn parse_node(v: &Value) -> anyhow::Result<MockNode> {
    Ok(MockNode {
        id: u8::try_from(number(v, "id", 0)?).context("`id` must fit in one byte")?,
        listening: v.get("listening").and_then(Value::as_bool).unwrap_or(false),
        generic: byte(v, "generic", 0x07)?,
        specific: byte(v, "specific", 0x01)?,
        nif: bytes(v, "nif")?,
    })
}

fn parse_config(v: &Value) -> anyhow::Result<MockConfig> {
    let nodes = match v.get("nodes") {
        None => Vec::new(),
        Some(list) => list
            .as_array()
            .context("`nodes` must be a list")?
            .iter()
            .map(parse_node)
            .collect::<anyhow::Result<Vec<_>>>()?,
    };
    let chip = match v.get("chip").and_then(Value::as_array) {
        None => (7, 0),
        Some(c) if c.len() == 2 => (
            u8::try_from(c[0].as_u64().context("`chip` holds two numbers")?)?,
            u8::try_from(c[1].as_u64().context("`chip` holds two numbers")?)?,
        ),
        Some(_) => bail!("`chip` must be [type, version]"),
    };
    Ok(MockConfig {
        home_id: u32::try_from(number(v, "home_id", 0xDEAD_BEEF)?)
            .context("`home_id` must fit in 32 bits")?,
        own_node: byte(v, "own_node", 1)?,
        library: v
            .get("library")
            .and_then(Value::as_str)
            .unwrap_or("Z-Wave 7.21")
            .to_string(),
        chip,
        nodes,
        nvm: bytes(v, "nvm")?,
        supports_node_id_setup: v
            .get("supports_node_id_setup")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        supports_nvm_ext: v
            .get("supports_nvm_ext")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let mut state: Option<String> = None;
    let mut link: Option<PathBuf> = None;
    let mut chatter: Option<u64> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--state" => state = Some(args.next().context("--state needs a value")?),
            "--link" => link = Some(PathBuf::from(args.next().context("--link needs a value")?)),
            "--chatter" => {
                let secs = args.next().context("--chatter needs a value")?;
                chatter = Some(
                    secs.parse()
                        .context("--chatter must be a whole number of seconds")?,
                );
            }
            other => bail!("unknown argument `{other}`\n{USAGE}"),
        }
    }
    let state = state.with_context(|| USAGE.to_string())?;
    let text = std::fs::read_to_string(&state).with_context(|| format!("reading {state}"))?;
    let json: Value = serde_json::from_str(&text).with_context(|| format!("parsing {state}"))?;
    let cfg = parse_config(&json)?;
    let first_node = cfg.nodes.first().map(|n| n.id);

    let (stick, path) = MockStick::spawn_pty(cfg)?;
    if let Some(link) = &link {
        // A leftover link from an earlier run is replaced.
        let _ = std::fs::remove_file(link);
        std::os::unix::fs::symlink(&path, link)
            .with_context(|| format!("linking {} to {}", link.display(), path.display()))?;
    }
    println!("PTY {}", path.display());
    std::io::stdout().flush()?;

    let chatty = async {
        match (chatter, first_node) {
            (Some(secs), Some(node)) if secs > 0 => loop {
                tokio::time::sleep(Duration::from_secs(secs)).await;
                // Battery Report (class 0x80, command 0x03), level 100.
                stick.inject(node, &[0x80, 0x03, 100]).await;
            },
            _ => std::future::pending::<()>().await,
        }
    };
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        () = chatty => {}
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    stick.close();
    if let Some(link) = &link {
        let _ = std::fs::remove_file(link);
    }
    Ok(())
}

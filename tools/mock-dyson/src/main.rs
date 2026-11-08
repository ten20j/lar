//! The `mock-dyson` binary:
//! `mock-dyson --device 127.0.0.1:18883=AB1-US-ABC1234A:secret [--device …] [--apply-delay-ms 200]`.
//! It prints `LISTENING <serial> <addr>` for each device, then runs until killed.

use std::io::Write;
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, bail};
use mock_dyson::DeviceSpec;

const USAGE: &str =
    "usage: mock-dyson --device <listen>=<serial>:<credential> [--device …] [--apply-delay-ms <n>]";

/// Parses `<listen>=<serial>:<credential>`.
fn parse_device(arg: &str) -> anyhow::Result<(SocketAddr, DeviceSpec)> {
    let (listen, rest) = arg
        .split_once('=')
        .with_context(|| format!("--device {arg:?}: expected <listen>=<serial>:<credential>"))?;
    let (serial, credential) = rest
        .split_once(':')
        .with_context(|| format!("--device {arg:?}: expected <serial>:<credential> after '='"))?;
    let listen: SocketAddr = listen
        .parse()
        .with_context(|| format!("--device: {listen:?} is not a socket address"))?;
    Ok((
        listen,
        DeviceSpec {
            serial: serial.to_string(),
            credential: credential.to_string(),
            product_type: "455".to_string(),
        },
    ))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let mut devices = Vec::new();
    let mut apply_delay = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--device" => {
                let v = args.next().context("--device needs a value")?;
                devices.push(parse_device(&v)?);
            }
            "--apply-delay-ms" => {
                let v = args.next().context("--apply-delay-ms needs a value")?;
                let ms: u64 = v.parse().context("--apply-delay-ms must be a number")?;
                apply_delay = Some(Duration::from_millis(ms));
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    if devices.is_empty() {
        bail!("no --device given\n{USAGE}");
    }
    let mut running = Vec::new();
    for (listen, spec) in devices {
        let serial = spec.serial.clone();
        let server = mock_dyson::start(listen, spec)
            .await
            .with_context(|| format!("cannot listen on {listen}"))?;
        if let Some(d) = apply_delay {
            server.handle.set_apply_delay(d);
        }
        // Scripts wait for these lines, so flush before anything else can happen.
        println!("LISTENING {serial} {}", server.addr);
        std::io::stdout().flush().context("flush stdout")?;
        running.push(server);
    }
    tokio::signal::ctrl_c().await.context("wait for ctrl-c")?;
    for server in running {
        server.stop().await;
    }
    Ok(())
}

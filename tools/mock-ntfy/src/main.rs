//! The `mock-ntfy` binary: `mock-ntfy --listen 127.0.0.1:18080 --keepalive-secs 45`.

use std::io::Write;
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use mock_ntfy::MockNtfy;

/// A tiny ntfy server for tests and CI.
#[derive(Parser)]
struct Args {
    /// Address to listen on.
    #[arg(long, default_value = "127.0.0.1:18080")]
    listen: SocketAddr,
    /// Seconds between keepalive events on each stream.
    #[arg(long, default_value_t = 45.0)]
    keepalive_secs: f64,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    anyhow::ensure!(
        args.keepalive_secs.is_finite() && args.keepalive_secs > 0.0,
        "--keepalive-secs must be a positive number"
    );
    let server = MockNtfy::start(args.listen, Duration::from_secs_f64(args.keepalive_secs))
        .await
        .with_context(|| format!("cannot listen on {}", args.listen))?;
    // Scripts wait for this line, so flush it before anything else can happen.
    println!("LISTENING {}", server.addr());
    std::io::stdout().flush().context("flush stdout")?;
    tokio::signal::ctrl_c().await.context("wait for ctrl-c")?;
    Ok(())
}

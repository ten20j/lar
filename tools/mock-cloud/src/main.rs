//! The `mock-cloud` binary: `mock-cloud --listen 127.0.0.1:18081`.

use std::io::Write;
use std::net::SocketAddr;

use anyhow::Context;
use clap::Parser;

/// Mock Home Connect, LG ThinQ and Pushover servers for tests and CI.
#[derive(Parser)]
struct Args {
    /// Address to listen on.
    #[arg(long, default_value = "127.0.0.1:18081")]
    listen: SocketAddr,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let server = mock_cloud::start(args.listen)
        .await
        .with_context(|| format!("cannot listen on {}", args.listen))?;
    // Scripts wait for this line, so flush it before anything else can happen.
    println!("LISTENING {}", server.addr);
    std::io::stdout().flush().context("flush stdout")?;
    tokio::signal::ctrl_c().await.context("wait for ctrl-c")?;
    server.stop().await;
    Ok(())
}

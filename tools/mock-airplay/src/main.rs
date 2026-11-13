//! `mock-airplay --name NAME [--model MODEL] [--port PORT] [--fault SPEC]...`
//!
//! Prints `LISTENING 127.0.0.1:<port>`, then one JSON line per event (audio events are summed once
//! per second as `{"event":"audio","packets":N}`), until stdin closes or SIGTERM arrives.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use clap::Parser;
use mock_airplay::{Fault, MockConfig, MockEvent, MockReceiver};
use tokio::signal::unix::{SignalKind, signal};

/// A fake AirPlay 2 speaker on 127.0.0.1.
#[derive(Debug, Parser)]
#[command(name = "mock-airplay", version, about)]
struct Args {
    /// The speaker's name.
    #[arg(long)]
    name: String,
    /// The speaker's model.
    #[arg(long, default_value = "AudioAccessory5,1")]
    model: String,
    /// The TCP port to listen on; 0 picks a free one.
    #[arg(long, default_value_t = 0)]
    port: u16,
    /// A fault to inject: refuse-pairing=N, wrong-proof, wrong-proof-once, busy=N, drop-after=N,
    /// silent-feedback, no-event-channel, slow=500ms. Repeatable.
    #[arg(long = "fault", value_name = "SPEC")]
    faults: Vec<String>,
}

/// Parses a duration such as `500ms` or `2s`.
fn parse_duration(text: &str) -> anyhow::Result<Duration> {
    if let Some(ms) = text.strip_suffix("ms") {
        return Ok(Duration::from_millis(ms.parse().context("milliseconds")?));
    }
    if let Some(s) = text.strip_suffix('s') {
        return Ok(Duration::from_secs(s.parse().context("seconds")?));
    }
    bail!("a duration ends in ms or s, got {text:?}")
}

/// Parses one `--fault` value.
fn parse_fault(spec: &str) -> anyhow::Result<Fault> {
    let (name, value) = match spec.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (spec, None),
    };
    let need =
        |what: &str| value.ok_or_else(|| anyhow!("fault {name} needs {what}, as {name}={what}"));
    Ok(match name {
        "refuse-pairing" => {
            Fault::RefusePairing(need("a TLV error code")?.parse().context("error code")?)
        }
        "wrong-proof" => Fault::WrongProof,
        "wrong-proof-once" => Fault::WrongProofOnce,
        "busy" => Fault::BusyOnSetup(need("a count")?.parse().context("count")?),
        "drop-after" => {
            Fault::DropAfterPackets(need("a packet count")?.parse().context("packet count")?)
        }
        "silent-feedback" => Fault::SilentFeedback,
        "no-event-channel" => Fault::NoEventChannel,
        "slow" => Fault::SlowResponses(parse_duration(need("a duration")?)?),
        other => bail!("unknown fault {other:?}"),
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let faults = args
        .faults
        .iter()
        .map(|s| parse_fault(s))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let cfg = MockConfig {
        name: args.name,
        model: args.model,
        initial_volume_db: -20.0,
        faults,
    };
    let mock =
        MockReceiver::start_on(cfg, SocketAddr::from((Ipv4Addr::LOCALHOST, args.port))).await?;
    println!("LISTENING {}", mock.addr());

    // Stdin is read on a plain thread: tokio's stdin needs a feature this workspace doesn't enable.
    let (stdin_closed, stdin_closed_rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        let mut sink = [0u8; 256];
        while matches!(std::io::Read::read(&mut std::io::stdin(), &mut sink), Ok(n) if n > 0) {}
        let _ = stdin_closed.send(());
    });
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::pin!(stdin_closed_rx);

    let mut seen = 0usize;
    let mut audio_packets = 0u64;
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    let mut last_audio_line = tokio::time::Instant::now();
    loop {
        tokio::select! {
            _ = &mut stdin_closed_rx => break,
            _ = terminate.recv() => break,
            _ = tick.tick() => {}
        }
        let events = mock.events();
        for event in events.get(seen..).unwrap_or_default() {
            if matches!(event, MockEvent::Audio { .. }) {
                audio_packets += 1;
            } else {
                println!("{}", event.to_json_line());
            }
        }
        seen = events.len();
        if last_audio_line.elapsed() >= Duration::from_secs(1) {
            if audio_packets > 0 {
                println!("{{\"event\":\"audio\",\"packets\":{audio_packets}}}");
                audio_packets = 0;
            }
            last_audio_line = tokio::time::Instant::now();
        }
    }
    if audio_packets > 0 {
        println!("{{\"event\":\"audio\",\"packets\":{audio_packets}}}");
    }
    mock.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fault_specs_parse() {
        assert_eq!(
            parse_fault("refuse-pairing=2").unwrap(),
            Fault::RefusePairing(2)
        );
        assert_eq!(parse_fault("wrong-proof").unwrap(), Fault::WrongProof);
        assert_eq!(
            parse_fault("wrong-proof-once").unwrap(),
            Fault::WrongProofOnce
        );
        assert_eq!(parse_fault("busy=2").unwrap(), Fault::BusyOnSetup(2));
        assert_eq!(
            parse_fault("drop-after=50").unwrap(),
            Fault::DropAfterPackets(50)
        );
        assert_eq!(
            parse_fault("silent-feedback").unwrap(),
            Fault::SilentFeedback
        );
        assert_eq!(
            parse_fault("no-event-channel").unwrap(),
            Fault::NoEventChannel
        );
        assert_eq!(
            parse_fault("slow=500ms").unwrap(),
            Fault::SlowResponses(Duration::from_millis(500))
        );
        assert_eq!(
            parse_fault("slow=2s").unwrap(),
            Fault::SlowResponses(Duration::from_secs(2))
        );
    }

    #[test]
    fn bad_fault_specs_are_errors() {
        assert!(parse_fault("busy").is_err());
        assert!(parse_fault("busy=x").is_err());
        assert!(parse_fault("slow=5").is_err());
        assert!(parse_fault("explode").is_err());
    }
}

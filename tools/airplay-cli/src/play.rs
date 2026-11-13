//! `airplay-cli test`, `tone` and `play`. Playing goes through a `Player` over `SessionConnector`, as the plugin does.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use lar_airplay::audio::Clip;
use lar_airplay::player::{Player, PlayerEvent, SessionConnector};
use lar_airplay::session::self_test;
use lar_airplay::{PlayEnd, PlayOptions, Repeat, Target};
use tokio::sync::broadcast::error::RecvError;

use crate::target::{resolve_all, session_config};
use crate::{PlayArgs, TestArgs, ToneArgs};

/// The longest tone: the clip limit in lar-airplay is 120 s.
const MAX_TONE_SECONDS: u32 = 60;

/// Resolves every speaker. On any failure it prints the reasons and gives None.
async fn targets(specs: &[String]) -> Option<Vec<Target>> {
    let mut out = Vec::new();
    let mut bad = false;
    for result in resolve_all(specs).await {
        match result {
            Ok(r) => match r.info.as_ref().map(|i| i.usable()) {
                Some(Err(reason)) => {
                    eprintln!("{} {reason}", r.target.name);
                    bad = true;
                }
                _ => out.push(r.target),
            },
            Err(message) => {
                eprintln!("{message}");
                bad = true;
            }
        }
    }
    (!bad).then_some(out)
}

/// `test`: connect and pair with each speaker; with `--deep` also play 1 s of silence.
pub async fn test(args: TestArgs) -> anyhow::Result<ExitCode> {
    let cfg = session_config();
    let mut failed = false;
    for result in resolve_all(&args.speakers).await {
        let target = match result {
            Ok(r) => r.target,
            Err(message) => {
                eprintln!("{message}");
                failed = true;
                continue;
            }
        };
        match self_test(&target, &cfg, args.deep).await {
            Ok(report) => {
                let mut line = format!(
                    "{}: ok ({}, connect {} ms, pair {} ms",
                    report.name,
                    report.model.as_deref().unwrap_or("unknown model"),
                    report.connect_ms,
                    report.pair_ms
                );
                if let Some(ms) = report.stream_ms {
                    line.push_str(&format!(", stream {ms} ms"));
                }
                println!("{line})");
            }
            Err(e) => {
                eprintln!("{}: FAILED: {e}", target.name);
                failed = true;
            }
        }
    }
    Ok(exit(!failed))
}

/// `tone`: play a sine tone.
pub async fn tone(args: ToneArgs) -> anyhow::Result<ExitCode> {
    if !(0.0..=1.0).contains(&args.volume) {
        anyhow::bail!("the volume must be from 0.0 to 1.0");
    }
    if !(20..=20_000).contains(&args.hz) {
        anyhow::bail!("the pitch must be from 20 to 20000 Hz");
    }
    if !(1..=MAX_TONE_SECONDS).contains(&args.seconds) {
        anyhow::bail!("the tone must last from 1 to {MAX_TONE_SECONDS} seconds");
    }
    let Some(targets) = targets(&args.speakers).await else {
        return Ok(ExitCode::FAILURE);
    };
    let clip = Clip::tone(args.hz, args.seconds * 1000);
    let opts = PlayOptions {
        volume: Some(args.volume),
        repeat: Repeat::Once,
        max_duration: None,
    };
    Ok(exit(run_play(targets, clip, opts).await))
}

/// `play`: play a WAV file.
pub async fn play(args: PlayArgs) -> anyhow::Result<ExitCode> {
    if let Some(v) = args.volume
        && !(0.0..=1.0).contains(&v)
    {
        anyhow::bail!("the volume must be from 0.0 to 1.0");
    }
    // Reading a file must not block the runtime (rule 4).
    let path = args.file.clone();
    let clip = match tokio::task::spawn_blocking(move || Clip::load(&path)).await? {
        Ok(clip) => clip,
        Err(e) => {
            eprintln!("{}: {e}", args.file.display());
            return Ok(ExitCode::FAILURE);
        }
    };
    let Some(targets) = targets(&args.speakers).await else {
        return Ok(ExitCode::FAILURE);
    };
    let opts = PlayOptions {
        volume: args.volume,
        repeat: args.repeat,
        max_duration: args.max_duration,
    };
    Ok(exit(run_play(targets, clip, opts).await))
}

fn exit(ok: bool) -> ExitCode {
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Starts every speaker, waits until each has ended, and stops them all on Ctrl-C. True when none failed.
async fn run_play(targets: Vec<Target>, clip: Clip, opts: PlayOptions) -> bool {
    let player = Player::new(Arc::new(SessionConnector {
        cfg: session_config(),
    }));
    let mut events = player.subscribe();
    let mut ok = true;

    let started = tokio::select! {
        report = player.play(targets, clip, opts) => report,
        _ = tokio::signal::ctrl_c() => {
            println!("stopping");
            player.shutdown().await;
            return true;
        }
    };
    for name in &started.started {
        println!("{name}: playing");
    }
    for (name, error) in &started.failed {
        eprintln!("{name}: FAILED: {error}");
        ok = false;
    }
    let mut running: Vec<String> = started.started;

    while !running.is_empty() {
        tokio::select! {
            event = events.recv() => match event {
                Ok(PlayerEvent::Ended { name, end }) => {
                    running.retain(|n| *n != name);
                    match end {
                        Ok(PlayEnd::Finished) => println!("{name}: finished"),
                        Ok(PlayEnd::Stopped) => println!("{name}: stopped"),
                        Ok(PlayEnd::TimedOut) => println!("{name}: stopped at the time limit"),
                        Err(e) => {
                            eprintln!("{name}: FAILED: {e}");
                            ok = false;
                        }
                    }
                }
                Ok(PlayerEvent::Retrying { name, error, attempt, wait }) => {
                    eprintln!("{name}: {error}; trying again in {} s (try {attempt})", wait.as_secs());
                }
                Ok(PlayerEvent::Started { .. }) => {}
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            _ = tokio::signal::ctrl_c() => {
                println!("stopping");
                // FLUSH, restore the volume and TEARDOWN happen inside stop (at most 2 s).
                player.shutdown().await;
                return ok;
            }
        }
    }
    // Let the sessions finish their goodbye before the process ends.
    tokio::time::timeout(Duration::from_secs(3), player.shutdown())
        .await
        .ok();
    ok
}

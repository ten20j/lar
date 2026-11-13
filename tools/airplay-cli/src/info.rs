//! `airplay-cli info`: the plain /info, the pairing, the encrypted /info, and what the features mean.

use std::net::IpAddr;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use lar_airplay::conn::{ConnTiming, Connection, SenderIds};
use lar_airplay::discovery::SpeakerInfo;
use lar_airplay::plist::Value;
use lar_airplay::{Random, SystemRandom};

use crate::InfoArgs;
use crate::capture::render_plist;
use crate::target::{Resolved, resolve_all};

/// Shows one speaker. Exit status 1 when it can't be found, reached or paired with.
pub async fn run(args: InfoArgs) -> anyhow::Result<ExitCode> {
    let specs = [args.speaker];
    let Some(found) = resolve_all(&specs).await.into_iter().next() else {
        return Ok(ExitCode::FAILURE);
    };
    let Resolved { target, info } = match found {
        Ok(r) => r,
        Err(message) => {
            eprintln!("{message}");
            return Ok(ExitCode::FAILURE);
        }
    };
    println!("{} at {}", target.name, target.addr);

    let rng: Arc<dyn Random> = Arc::new(SystemRandom);
    let ids = SenderIds::random(&*rng);
    let mut conn = match Connection::connect(target.addr, ids, ConnTiming::default()).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("can't connect: {e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    let plain = match conn.info().await {
        Ok(v) => v,
        Err(e) => {
            eprintln!("plain /info failed: {e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    println!("\nplain /info:\n{}", render_plist(&plain, 2));

    // The record from discovery is the better source for the features; /info is the fallback.
    let from_info = speaker_from_info(&plain, &target.name, target.addr.ip(), target.addr.port());
    let decoded = info.as_ref().unwrap_or(&from_info);
    println!(
        "\nfeatures (from {}):",
        if info.is_some() { "discovery" } else { "/info" }
    );
    print!("{}", describe(decoded));

    let t = Instant::now();
    if let Err(e) = conn.pair_transient(rng).await {
        println!("\npairing: failed: {e}");
        conn.close().await;
        return Ok(ExitCode::FAILURE);
    }
    println!("\npairing: ok ({} ms)", t.elapsed().as_millis());
    let code = match conn.info().await {
        Ok(v) => {
            println!("\nencrypted /info:\n{}", render_plist(&v, 2));
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("\nencrypted /info: failed: {e}");
            ExitCode::FAILURE
        }
    };
    conn.close().await;
    Ok(code)
}

/// A `SpeakerInfo` made from what /info says, so that its decoding can be reused.
fn speaker_from_info(plain: &Value, name: &str, ip: IpAddr, port: u16) -> SpeakerInfo {
    let text = |key: &str| plain.get(key).and_then(Value::as_str).map(str::to_string);
    let number = |key: &str| plain.get(key).and_then(Value::as_int);
    SpeakerInfo {
        name: name.to_string(),
        host: ip.to_string(),
        addrs: vec![ip],
        port,
        device_id: text("deviceID").unwrap_or_default(),
        model: text("model").unwrap_or_default(),
        os_version: None,
        source_version: text("sourceVersion"),
        // /info writes a 64-bit number; a negative one is the same bits.
        features: number("features").map_or(0, |n| u64::from_ne_bytes(n.to_ne_bytes())),
        flags: number("statusFlags").map_or(0, |n| u32::try_from(n).unwrap_or(0)),
        acl: None,
    }
}

/// The decoded features, one per line.
fn describe(s: &SpeakerInfo) -> String {
    let yes = |b: bool| if b { "yes" } else { "no" };
    let mut out = String::new();
    out.push_str(&format!(
        "  raw features: {:#018x}, flags: {:#x}\n",
        s.features, s.flags
    ));
    out.push_str(&format!("  AirPlay 2: {}\n", yes(s.airplay2())));
    out.push_str(&format!(
        "  transient pairing: {}\n",
        yes(s.transient_pairing())
    ));
    out.push_str(&format!("  PIN required: {}\n", yes(s.pin_required())));
    out.push_str(&format!(
        "  password required: {}\n",
        yes(s.password_required())
    ));
    out.push_str(&match s.acl {
        Some(_) => format!("  home members only (acl): {}\n", yes(s.home_only())),
        None => "  home members only (acl): unknown (only discovery tells)\n".to_string(),
    });
    out.push_str(&match s.usable() {
        Ok(()) => "  usable by Lar: yes\n".to_string(),
        Err(reason) => format!("  usable by Lar: no, it {reason}\n"),
    });
    out
}

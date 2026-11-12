//! `zwave-cli include` and `exclude` (D62, D74, D75, card IN).
//!
//! The PIN is asked for before pairing starts, so it can be typed at the Mac and the button
//! pressed afterwards. It is never echoed, logged or printed.

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, bail};
use lar_zwave::{GrantPolicy, InclusionUi};

use crate::{keys, port};

/// Prints each progress line.
struct Console;

impl InclusionUi for Console {
    fn status(&self, text: &str) {
        println!("{text}");
    }
}

/// Parses a PIN: exactly 5 digits, 0 to 65535.
pub(crate) fn parse_pin(text: &str) -> anyhow::Result<u16> {
    let t = text.trim();
    if t.len() != 5 || !t.bytes().all(|b| b.is_ascii_digit()) {
        bail!("the PIN must be 5 digits");
    }
    t.parse::<u16>()
        .map_err(|_| anyhow::anyhow!("the PIN must be a number from 00000 to 65535"))
}

/// Turns terminal echo on or off with `stty`; failures (no terminal) are ignored.
fn echo(on: bool) {
    let _ = std::process::Command::new("stty")
        .arg(if on { "echo" } else { "-echo" })
        .status();
}

/// Gets the PIN: `ZWAVE_PIN` (tests), otherwise a hidden prompt on the terminal.
fn read_pin() -> anyhow::Result<u16> {
    if let Ok(v) = std::env::var("ZWAVE_PIN") {
        return parse_pin(&v);
    }
    print!("PIN of the device (5 digits, from its label; not shown): ");
    std::io::stdout().flush().ok();
    echo(false);
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    echo(true);
    println!();
    read.context("reading the PIN")?;
    parse_pin(&line)
}

/// `zwave-cli include`.
pub(crate) async fn include(
    port_arg: Option<&Path>,
    secrets: &Path,
    no_pin: bool,
    wait: Duration,
) -> anyhow::Result<()> {
    let keys = keys::read_secrets(secrets)?;
    let pin = if no_pin { None } else { Some(read_pin()?) };
    let path = port::choose(port_arg)?;
    let (ctrl, _events) = port::open_controller(&path, keys).await?;
    let policy = GrantPolicy {
        pin,
        // D63: Access Control only if the sensor asks for it and a PIN was given.
        allow_access_control: pin.is_some(),
    };
    let result = ctrl.include(policy, wait, &Console).await;
    ctrl.close().await;
    let done = result?;

    println!();
    println!("Paired node {}.", done.node);
    if done.granted.is_empty() {
        println!("Security:   none");
    } else {
        let names: Vec<&str> = done.granted.iter().map(|c| c.name()).collect();
        println!("Security:   {}", names.join(", "));
    }
    if let Some(dsk) = &done.dsk {
        println!("DSK (after the PIN block): {dsk}");
    }
    println!(
        "Lifeline:   {}",
        if done.lifeline {
            "set"
        } else {
            "NOT confirmed"
        }
    );
    match done.wake_up_seconds {
        Some(s) => println!("Wake-up:    every {s} s, reports to Lar"),
        None => println!("Wake-up:    no answer"),
    }
    match done.battery {
        Some(b) => println!("Battery:    {b}%"),
        None => println!("Battery:    no answer"),
    }
    println!();
    println!("Add this to plugins/zwave.yaml (fill in name and kind):");
    match done.class {
        Some(c) => println!(
            "  - {{id: {}, name: ?, kind: ?, security: {}}}",
            done.node,
            c.name()
        ),
        None => println!("  - {{id: {}, name: ?, kind: ?}}", done.node),
    }
    Ok(())
}

/// `zwave-cli exclude`.
pub(crate) async fn exclude(port_arg: Option<&Path>, wait: Duration) -> anyhow::Result<()> {
    let path = port::choose(port_arg)?;
    let (ctrl, _events) = port::open_controller(&path, Default::default()).await?;
    let result = ctrl.exclude(wait, &Console).await;
    ctrl.close().await;
    match result?.node {
        Some(n) => println!("Node {n} was removed from the network."),
        None => println!("A device left that was not in this network."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_five_digits() {
        assert_eq!(parse_pin("12345\n").unwrap(), 12345);
        assert_eq!(parse_pin("00007").unwrap(), 7);
        assert!(parse_pin("1234").is_err());
        assert!(parse_pin("123456").is_err());
        assert!(parse_pin("99999").is_err());
        assert!(parse_pin("12a45").is_err());
        let msg = parse_pin("99999").unwrap_err().to_string();
        assert!(!msg.contains("99999"));
    }
}

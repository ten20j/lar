//! `airplay-cli discover`: list the speakers that answer.

use std::process::ExitCode;

use lar_airplay::discovery::{SpeakerInfo, discover, discover_via};

use crate::DiscoverArgs;
use crate::target::address_of;

/// Runs one discovery and prints a table. Finding nobody is not a failure.
pub async fn run(args: DiscoverArgs) -> anyhow::Result<ExitCode> {
    let mut found = match args.mdns_dest {
        Some(dest) => discover_via(dest, args.timeout).await,
        None => discover(args.timeout).await,
    }?;
    if found.is_empty() {
        println!("no speakers found");
        return Ok(ExitCode::SUCCESS);
    }
    found.sort_by_key(|s| s.name.to_lowercase());
    print!("{}", table(&found));
    Ok(ExitCode::SUCCESS)
}

/// The text of the table: name, model, software, address, and "usable" or the reason.
fn table(found: &[SpeakerInfo]) -> String {
    let rows: Vec<[String; 5]> = found
        .iter()
        .map(|s| {
            [
                s.name.clone(),
                s.model.clone(),
                s.os_version
                    .clone()
                    .or_else(|| s.source_version.clone())
                    .unwrap_or_else(|| "-".into()),
                address_of(s).map_or_else(|| "-".into(), |a| a.to_string()),
                match s.usable() {
                    Ok(()) => "usable".to_string(),
                    Err(reason) => format!("not usable: {reason}"),
                },
            ]
        })
        .collect();
    let head = ["NAME", "MODEL", "SOFTWARE", "ADDRESS", "STATUS"].map(String::from);
    let mut widths = [0usize; 5];
    for row in std::iter::once(&head).chain(&rows) {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    for row in std::iter::once(&head).chain(&rows) {
        let mut line = String::new();
        for (i, cell) in row.iter().enumerate() {
            if i + 1 == row.len() {
                line.push_str(cell);
            } else {
                line.push_str(&format!("{cell:<width$}  ", width = widths[i]));
            }
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

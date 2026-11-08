//! `cargo xtask size`: build `lar` and record the stripped binary size.

use std::path::Path;
use std::process::Command;

use anyhow::Result;

use crate::model::{Kind, Size};
use crate::sample::{self, BuildSpec};

/// Runs the command.
pub fn run(args: &crate::SizeArgs) -> Result<()> {
    let ws = sample::workspace()?;
    let spec = BuildSpec {
        target: args.target.clone(),
        profile: args.profile.clone(),
        features: args.features.clone(),
        no_default_features: args.no_default_features,
    };
    let bin = sample::build_lar(&ws, &spec)?;
    let stripped = stripped_size(&bin)?;

    let mut report = sample::new_report(&ws, Kind::Size, &spec);
    report.size = Some(Size {
        stripped_bytes: stripped,
    });
    let path = sample::write_report(&ws, &report)?;
    save_bloat(&spec, &ws.root, &path);

    println!("| metric | value |\n|---|---|");
    println!("| target | {} |", report.build.target);
    println!("| profile | {} |", report.build.profile);
    println!("| features | {} |", report.build.features.join(", "));
    println!(
        "| stripped binary | {stripped} bytes ({:.2} MB) |",
        stripped as f64 / 1e6
    );
    Ok(())
}

/// Size of the binary after stripping a copy of it.
///
/// Release profiles already strip, so this is usually the file size; for others it gives the
/// comparable number. If `strip` can't handle the file (a foreign target), the original size is
/// the answer, which is right whenever the profile stripped it.
pub(crate) fn stripped_size(bin: &Path) -> Result<u64> {
    let original = sample::file_len(bin)?;
    let tmp = bin.with_extension("stripped");
    std::fs::copy(bin, &tmp)?;
    let ok = Command::new("strip")
        .arg(&tmp)
        .output()
        .is_ok_and(|o| o.status.success());
    let stripped = if ok {
        sample::file_len(&tmp)?
    } else {
        original
    };
    let _ = std::fs::remove_file(&tmp);
    Ok(stripped.min(original))
}

/// If cargo-bloat is installed, saves its crate breakdown next to the JSON.
fn save_bloat(spec: &BuildSpec, root: &Path, json: &Path) {
    let have = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["bloat", "--version"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !have {
        eprintln!("cargo-bloat not installed; skipping the crate breakdown");
        return;
    }
    let mut cmd = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.args([
        "bloat",
        "--profile",
        "bloat",
        "--crates",
        "-n",
        "25",
        "-p",
        "lar",
    ]);
    if let Some(t) = &spec.target {
        cmd.args(["--target", t]);
    }
    if let Some(f) = &spec.features {
        cmd.args(["--features", f]);
    }
    if spec.no_default_features {
        cmd.arg("--no-default-features");
    }
    match cmd.current_dir(root).output() {
        Ok(o) if o.status.success() => {
            let out = json.with_extension("bloat.txt");
            if let Err(e) = std::fs::write(&out, &o.stdout) {
                eprintln!("cannot write {}: {e}", out.display());
            }
        }
        _ => eprintln!("cargo bloat failed; skipping the crate breakdown"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stripped_is_never_larger_than_the_file() {
        let exe = std::env::current_exe().unwrap();
        let original = sample::file_len(&exe).unwrap();
        let stripped = stripped_size(&exe).unwrap();
        assert!(stripped > 0 && stripped <= original);
    }
}

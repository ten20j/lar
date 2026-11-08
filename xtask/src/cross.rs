//! `cargo xtask cross`: build `lar` for another target with `cargo zigbuild`, record its size.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::model::{Kind, Size};
use crate::sample::{self, BuildSpec, Workspace};

/// A `--target` value, which may carry a glibc version (`aarch64-unknown-linux-gnu.2.36`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The value exactly as given; zigbuild gets this.
    pub full: String,
    /// The Rust target triple: what cargo's output directory and the result JSON use.
    pub triple: String,
}

/// Splits a glibc suffix (`.2.36`) off a target.
pub fn parse_target(s: &str) -> Result<Target> {
    let s = s.trim();
    let (triple, suffix) = match s.split_once('.') {
        Some((t, v)) => (t, Some(v)),
        None => (s, None),
    };
    if triple.is_empty() || triple.starts_with('-') {
        bail!("bad target `{s}`");
    }
    if let Some(v) = suffix {
        let ok = !v.is_empty()
            && v.split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        if !ok {
            bail!("bad glibc version in target `{s}` (expected something like `{triple}.2.36`)");
        }
    }
    Ok(Target {
        full: s.to_string(),
        triple: triple.to_string(),
    })
}

/// The arguments after `cargo` for the zigbuild invocation.
pub fn zigbuild_args(target: &Target, profile: &str, features: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = ["zigbuild", "-p", "lar", "--target"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    a.push(target.full.clone());
    a.push("--profile".into());
    a.push(profile.into());
    if let Some(f) = features {
        a.push("--features".into());
        a.push(f.into());
    }
    a
}

const INSTALL_HINT: &str = "cargo-zigbuild is not installed. Install it with:\n  \
     brew install zig\n  cargo install --locked cargo-zigbuild";

fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// Builds `lar` for `target` and returns the binary and the spec (with the suffix-free triple).
pub fn build(
    ws: &Workspace,
    target: &Target,
    profile: &str,
    features: Option<&str>,
) -> Result<(PathBuf, BuildSpec)> {
    let have = Command::new(cargo())
        .args(["zigbuild", "--help"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !have {
        bail!("{INSTALL_HINT}");
    }
    eprintln!("cross-building lar for {} ({profile})...", target.full);
    let status = Command::new(cargo())
        .args(zigbuild_args(target, profile, features))
        .current_dir(&ws.root)
        .status()
        .context("running cargo zigbuild")?;
    if !status.success() {
        bail!(
            "cargo zigbuild failed (is zig installed? `brew install zig`; and the target \
             added by rust-toolchain.toml?)"
        );
    }
    let spec = BuildSpec {
        target: Some(target.triple.clone()),
        profile: profile.to_string(),
        features: features.map(str::to_string),
        no_default_features: false,
    };
    let bin = sample::binary_path(ws, &spec);
    if !bin.exists() {
        bail!("zigbuild finished but {} does not exist", bin.display());
    }
    Ok((bin, spec))
}

/// Runs the command.
pub fn run(args: &crate::CrossArgs) -> Result<()> {
    let ws = sample::workspace()?;
    let target = parse_target(&args.target)?;
    let (bin, spec) = build(&ws, &target, &args.profile, args.features.as_deref())?;
    let stripped = crate::size::stripped_size(&bin)?;

    let mut report = sample::new_report(&ws, Kind::Size, &spec);
    report.size = Some(Size {
        stripped_bytes: stripped,
    });
    sample::write_report(&ws, &report)?;

    println!("| metric | value |\n|---|---|");
    println!("| target | {} |", target.full);
    println!("| profile | {} |", report.build.profile);
    println!("| features | {} |", report.build.features.join(", "));
    println!(
        "| stripped binary | {stripped} bytes ({:.2} MB) |",
        stripped as f64 / 1e6
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glibc_suffix_is_stripped_for_the_triple_only() {
        let t = parse_target("aarch64-unknown-linux-gnu.2.36").unwrap();
        assert_eq!(t.triple, "aarch64-unknown-linux-gnu");
        assert_eq!(t.full, "aarch64-unknown-linux-gnu.2.36");
        let t = parse_target("aarch64-unknown-linux-musl").unwrap();
        assert_eq!(t.triple, t.full);
    }

    #[test]
    fn bad_targets_are_rejected() {
        for bad in [
            "",
            ".2.36",
            "-x",
            "aarch64-unknown-linux-gnu.",
            "x.2.",
            "x.abc",
        ] {
            assert!(parse_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn zigbuild_command_line() {
        let t = parse_target("aarch64-unknown-linux-gnu.2.36").unwrap();
        assert_eq!(
            zigbuild_args(&t, "release", None),
            [
                "zigbuild",
                "-p",
                "lar",
                "--target",
                "aarch64-unknown-linux-gnu.2.36",
                "--profile",
                "release"
            ]
        );
        let a = zigbuild_args(&t, "release-oz", Some("ui,mimalloc"));
        assert_eq!(a[a.len() - 2..], ["--features", "ui,mimalloc"]);
        assert!(a.contains(&"release-oz".to_string()));
    }
}

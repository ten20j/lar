//! `zwave-cli backup` (D69): the stick's NVM image in a file that only Jim can read.

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, bail};
use lar_zwave::security::Keys;

use crate::port;

/// `zwave-cli backup FILE [--force]`.
pub(crate) async fn run(port: Option<&Path>, file: &Path, force: bool) -> anyhow::Result<()> {
    // Check first, so Jim does not wait for a long read that cannot be saved.
    if !force && file.exists() {
        bail!(
            "{} already exists; use --force to overwrite it",
            file.display()
        );
    }
    let path = port::choose(port)?;
    let (ctrl, _events) = port::open_controller(&path, Keys::default()).await?;
    eprintln!("Reading the stick's memory. This can take a minute; the radio is off meanwhile.");
    let last_tenth = AtomicUsize::new(0);
    let progress = move |done: usize, total: usize| {
        if total == 0 {
            return;
        }
        let tenth = done * 10 / total;
        if last_tenth.swap(tenth, Ordering::Relaxed) != tenth {
            eprintln!("  {}%", tenth * 10);
        }
    };
    let image = ctrl.backup_nvm(&progress).await;
    ctrl.close().await;
    let image = image
        .map_err(port::explain)
        .context("reading the stick's memory")?;

    write_private(file, &image, force)?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &image);
    println!("Wrote {} ({} bytes)", file.display(), image.len());
    println!("SHA-256 {}", hex(digest.as_ref()));
    Ok(())
}

/// Writes the file with mode 0600 from the start. Without `force` the file must not exist.
pub(crate) fn write_private(file: &Path, bytes: &[u8], force: bool) -> anyhow::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).mode(0o600);
    if force {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    let mut out = options.open(file).with_context(|| {
        if force {
            format!("opening {}", file.display())
        } else {
            format!(
                "creating {} (it must not exist; use --force)",
                file.display()
            )
        }
    })?;
    // `--force` may reuse an older file with looser permissions.
    out.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    out.write_all(bytes)
        .and_then(|()| out.sync_all())
        .with_context(|| format!("writing {}", file.display()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_private_refuses_to_overwrite_without_force() {
        let file = std::env::temp_dir().join(format!("zwave-cli-bk-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        write_private(&file, b"one", false).unwrap();
        assert!(write_private(&file, b"two", false).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"one");
        write_private(&file, b"three", true).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"three");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_file(&file);
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn hex_is_lower_case() {
        assert_eq!(hex(&[0x0a, 0xff]), "0aff");
    }
}

//! `lar import dyson`: writes `plugins/dyson.yaml` and its secrets (Phase 2 plan D21; card IC).
//! Needs no running hub.

use std::process::ExitCode;

use crate::{DysonImportArgs, HistoryImportArgs};

/// Runs `lar import dyson`.
pub fn dyson(args: &DysonImportArgs) -> ExitCode {
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(feature = "dyson"))]
fn run(_args: &DysonImportArgs) -> Result<(), String> {
    Err("this build of lar was compiled without the dyson plugin".into())
}

#[cfg(feature = "dyson")]
fn run(args: &DysonImportArgs) -> Result<(), String> {
    use std::io::Read;

    use lar_plugin_dyson::import::{self, ImportedDevice};
    use lar_plugin_dyson::{DysonConfig, TemperatureUnit};

    use crate::UnitArg;

    let dir = args
        .client
        .config_dir()
        .ok_or("no config directory: pass --config <dir> or set LAR_CONFIG")?;
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }

    // Gather the devices and the header's source.
    let (new, notes, source) = if let Some(ssid) = &args.wifi_ssid {
        let [host] = args.hosts.as_slice() else {
            return Err("--wifi-ssid needs exactly one --host <host>".into());
        };
        let name = args.name.as_deref().ok_or("--wifi-ssid needs --name")?;
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| format!("reading the Wi-Fi password from stdin: {e}"))?;
        let password = line.trim_end_matches(['\n', '\r']);
        let device = import::from_wifi(ssid, password, name, host)?;
        (vec![device], Vec::new(), "the Wi-Fi sticker")
    } else if let Some(from) = &args.from {
        let json = if from == "-" {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| format!("reading stdin: {e}"))?;
            s
        } else {
            std::fs::read_to_string(from).map_err(|e| format!("reading {from}: {e}"))?
        };
        let (mut devices, notes) = import::from_ha_config_entries(&json)?;
        for h in &args.hosts {
            let (serial, host) = h
                .split_once('=')
                .filter(|(s, h)| !s.trim().is_empty() && !h.trim().is_empty())
                .ok_or_else(|| format!("--host \"{h}\" must look like SERIAL=HOST"))?;
            let device = devices
                .iter_mut()
                .find(|d| d.serial == serial.trim())
                .ok_or_else(|| {
                    format!(
                        "--host {}: no imported device has that serial",
                        serial.trim()
                    )
                })?;
            device.host = Some(host.trim().to_string());
        }
        (devices, notes, "Home Assistant (dyson_local)")
    } else {
        return Err("give --from <file|-> or --wifi-ssid".into());
    };

    let unit_arg = args.temperature_unit.map(|u| match u {
        UnitArg::Celsius => TemperatureUnit::Celsius,
        UnitArg::Fahrenheit => TemperatureUnit::Fahrenheit,
    });

    // Merge into an earlier import, if there is one.
    let path = dir.join("plugins").join("dyson.yaml");
    let (devices, unit): (Vec<ImportedDevice>, TemperatureUnit) =
        match std::fs::read_to_string(&path) {
            Ok(text) if text.starts_with(import::HEADER) => {
                let cfg = lar_config::load_plugin(&dir, "dyson").map_err(|e| {
                    format!("plugins/dyson.yaml could not be loaded, so it can't be merged: {e}")
                })?;
                let mut existing: DysonConfig = cfg
                    .parse()
                    .map_err(|e| format!("plugins/dyson.yaml: {e}"))?;
                lar_plugin_dyson::validate(&mut existing)
                    .map_err(|e| format!("plugins/dyson.yaml: {e}"))?;
                let unit = unit_arg.unwrap_or(existing.temperature_unit);
                (
                    import::merge(import::from_config(&existing), new.clone()),
                    unit,
                )
            }
            Ok(_) if !args.force => {
                return Err(
                    "plugins/dyson.yaml was written by hand; use --force to replace it".into(),
                );
            }
            Ok(_) => (new.clone(), unit_arg.unwrap_or_default()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (new.clone(), unit_arg.unwrap_or_default())
            }
            Err(e) => return Err(format!("reading plugins/dyson.yaml: {e}")),
        };

    let today = jiff::Zoned::now().date();
    let (text, secrets) = import::render(&devices, unit, source, today);
    let mut names: Vec<&str> = secrets.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
        return Err(format!(
            "two Dysons would share the secret name {}; give them different names",
            w[0]
        ));
    }
    lar_config::write::set_secrets(&dir, &secrets).map_err(|e| e.to_string())?;
    lar_config::write::write_plugin_file(&dir, "dyson", &text).map_err(|e| e.to_string())?;

    for note in &notes {
        println!("note: {note}");
    }
    for d in &new {
        match &d.host {
            Some(h) => println!("{} ({}): {h}", d.name, d.serial),
            None => {
                println!("{} ({}): host missing", d.name, d.serial);
                println!(
                    "  add its address with: --host {}=<ip address> (or edit plugins/dyson.yaml)",
                    d.serial
                );
            }
        }
    }
    println!("Wrote {}.", path.display());
    println!(
        "Run `lar check`, then restart Lar to load it (for the service: `launchctl kickstart -k gui/$(id -u)/dev.lar.hub`)."
    );
    Ok(())
}

/// Runs `lar import history` (Phase 3 plan section 10, card HI): HA's hourly statistics into
/// `history.db`. Card HI fills this in.
#[allow(unused_variables)] // card HI
pub fn history(args: &HistoryImportArgs) -> ExitCode {
    todo!("card HI")
}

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
/// `history.db`.
pub fn history(args: &HistoryImportArgs) -> ExitCode {
    match history_run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(feature = "history"))]
fn history_run(_args: &HistoryImportArgs) -> Result<(), String> {
    Err("this build of lar was compiled without history".into())
}

#[cfg(feature = "history")]
fn history_run(args: &HistoryImportArgs) -> Result<(), String> {
    use std::collections::BTreeMap;

    use lar_history::sqlite::SqliteHistory;
    use lar_history::{HistoryStore, SeriesKey, SeriesKind, ha_import};

    // Rows go in this many at a time, so each transaction stays short while Lar runs.
    const CHUNK: usize = 5_000;

    let dir = args
        .client
        .config_dir()
        .ok_or("no config directory: pass --config <dir> or set LAR_CONFIG")?;
    let config = lar_config::load(&dir).map_err(|e| e.to_string())?;
    let tz = match &config.lar.time_zone {
        Some(name) => {
            jiff::tz::TimeZone::get(name).map_err(|e| format!("unknown time_zone `{name}`: {e}"))?
        }
        None => jiff::tz::TimeZone::system(),
    };
    let db_path = if config.lar.history.path.is_relative() {
        dir.join(&config.lar.history.path)
    } else {
        config.lar.history.path.clone()
    };

    let ha = ha_import::open(&args.from).map_err(|e| format!("{}: {e}", args.from.display()))?;
    let mut store =
        SqliteHistory::open(&db_path).map_err(|e| format!("opening {}: {e}", db_path.display()))?;
    match ha.schema_version().map_err(|e| e.to_string())? {
        Some(v) => println!("Home Assistant database schema version: {v}"),
        None => println!("Home Assistant database schema version: unknown"),
    }
    println!(
        "Safe while Lar runs. A file copied while Home Assistant was running may miss its newest minutes."
    );

    let ha_stats: BTreeMap<String, ha_import::HaStatistic> = ha
        .statistics()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|s| (s.statistic_id.clone(), s))
        .collect();

    // Lar's units per entity, for the mismatch note.
    let lar_series = store.numeric_series().map_err(|e| e.to_string())?;
    let mut lar_units: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for k in &lar_series {
        lar_units
            .entry(k.entity_id.as_str())
            .or_default()
            .push(k.unit.as_str());
    }
    let entities: Vec<String> = if args.entities.is_empty() {
        lar_units.keys().map(|s| (*s).to_string()).collect()
    } else {
        args.entities.clone()
    };

    let local = |ts: jiff::Timestamp| {
        ts.to_zoned(tz.clone())
            .strftime("%Y-%m-%d %H:%M")
            .to_string()
    };
    let mut missing = Vec::new();
    let mut total = 0;
    for entity in &entities {
        let Some(stat) = ha_stats.get(entity) else {
            if !missing.contains(&entity.as_str()) {
                missing.push(entity.as_str());
            }
            continue;
        };
        let rows = ha.hourly(entity).map_err(|e| e.to_string())?;
        let key = SeriesKey {
            entity_id: entity.clone(),
            kind: SeriesKind::Numeric,
            unit: stat.unit.clone(),
        };
        let (mut imported, mut skipped) = (0, 0);
        for chunk in rows.chunks(CHUNK) {
            let r = store
                .import_hourly(&key, chunk)
                .map_err(|e| format!("{entity}: {e}"))?;
            imported += r.imported;
            skipped += r.skipped;
        }
        total += imported;
        let shown_unit = if stat.unit.is_empty() {
            "no unit"
        } else {
            &stat.unit
        };
        println!("{entity} ({shown_unit}): {imported} hours imported");
        if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
            println!("  from {} to {}", local(first.start), local(last.start));
        }
        if skipped > 0 {
            println!("  {skipped} hours skipped: Lar already has them");
        }
        if let Some(units) = lar_units.get(entity.as_str())
            && !units.contains(&stat.unit.as_str())
        {
            let ours: Vec<String> = units.iter().map(|u| format!("\"{u}\"")).collect();
            println!(
                "  note: Lar records this in {}, Home Assistant in \"{}\"; the import went into its own series (D33)",
                ours.join(", "),
                stat.unit
            );
        }
    }
    if !missing.is_empty() {
        println!(
            "Home Assistant has no statistics for: {}",
            missing.join(", ")
        );
    }
    println!("Imported {total} hours in all.");
    Ok(())
}

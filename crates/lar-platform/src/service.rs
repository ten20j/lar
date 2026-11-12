//! launchd and systemd service files and the commands that load them.
//!
//! `install`, `uninstall` and `status` pick the service manager of the OS they were compiled for.
//! The `*_launchd` and `*_systemd` variants are public so tests (and the CLI, if it ever needs to)
//! can run either flavour on any machine with a fake [`Runner`].
//!
//! References: `man launchd.plist` (Label, ProgramArguments, KeepAlive/SuccessfulExit,
//! ThrottleInterval, ProcessType, StandardOutPath), `man launchctl` (bootstrap, bootout, print),
//! and `man systemd.service` / `man systemd.exec` for the unit syntax and its `%` and quote rules.

use std::fs;
use std::path::{Path, PathBuf};

use crate::{PlatformError, Runner, SERVICE_LABEL, ServiceSpec};

/// The systemd unit name (without `.service`); fixed because it is only a file name.
const SYSTEMD_UNIT: &str = "lar";

/// The launchd property list for a user agent that runs `lar serve` and restarts it if it dies.
pub fn launchd_plist(spec: &ServiceSpec) -> String {
    let arg = |s: &str| format!("\t\t<string>{}</string>\n", xml_escape(s));
    let exe = spec.exe.to_string_lossy();
    let config = spec.config_dir.to_string_lossy();
    let log = spec.log_file.to_string_lossy();
    let stdio = stdio_log(spec);
    let stdio = stdio.to_string_lossy();

    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n");
    out.push_str("<plist version=\"1.0\">\n<dict>\n");
    out.push_str("\t<key>Label</key>\n");
    out.push_str(&format!(
        "\t<string>{}</string>\n",
        xml_escape(SERVICE_LABEL)
    ));
    out.push_str("\t<key>ProgramArguments</key>\n\t<array>\n");
    for a in [&*exe, "serve", "--config", &config, "--log-file", &log] {
        out.push_str(&arg(a));
    }
    out.push_str("\t</array>\n");
    // Ties the job to the app bundle that `install_launchd` builds, so macOS privacy settings
    // (Local Network) show and remember it as "Lar".
    out.push_str("\t<key>AssociatedBundleIdentifiers</key>\n\t<array>\n");
    out.push_str(&arg(SERVICE_LABEL));
    out.push_str("\t</array>\n");
    out.push_str("\t<key>RunAtLoad</key>\n\t<true/>\n");
    // Restart after a crash or kill, but not after a clean exit (`SuccessfulExit` false).
    out.push_str("\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n");
    out.push_str("\t<key>ThrottleInterval</key>\n\t<integer>10</integer>\n");
    out.push_str("\t<key>ProcessType</key>\n\t<string>Standard</string>\n");
    // For panics and anything printed before the log file is open.
    for key in ["StandardOutPath", "StandardErrorPath"] {
        out.push_str(&format!("\t<key>{key}</key>\n"));
        out.push_str(&format!("\t<string>{}</string>\n", xml_escape(&stdio)));
    }
    out.push_str("\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>LAR_LOG</key>\n\t\t<string>info</string>\n\t</dict>\n");
    out.push_str("</dict>\n</plist>\n");
    out
}

/// The systemd user unit for the same job.
pub fn systemd_unit(spec: &ServiceSpec) -> String {
    let exec: Vec<String> = [
        &*spec.exe.to_string_lossy(),
        "serve",
        "--config",
        &spec.config_dir.to_string_lossy(),
        "--log-file",
        &spec.log_file.to_string_lossy(),
    ]
    .iter()
    .map(|a| systemd_quote(a))
    .collect();
    format!(
        "[Unit]\nDescription=Lar home automation hub\n\n\
         [Service]\nExecStart={}\nRestart=on-failure\nRestartSec=10\nEnvironment=LAR_LOG=info\n\n\
         [Install]\nWantedBy=default.target\n",
        exec.join(" ")
    )
}

/// Writes the service file under `home`, loads it, and returns the file's path.
pub fn install(
    spec: &ServiceSpec,
    home: &Path,
    runner: &dyn Runner,
) -> Result<PathBuf, PlatformError> {
    if cfg!(target_os = "macos") {
        install_launchd(spec, home, runner)
    } else if cfg!(target_os = "linux") {
        install_systemd(spec, home, runner)
    } else {
        Err(PlatformError::Unsupported)
    }
}

/// Unloads the service and deletes its file.
pub fn uninstall(home: &Path, runner: &dyn Runner) -> Result<(), PlatformError> {
    if cfg!(target_os = "macos") {
        uninstall_launchd(home, runner)
    } else if cfg!(target_os = "linux") {
        uninstall_systemd(home, runner)
    } else {
        Err(PlatformError::Unsupported)
    }
}

/// A short human-readable description of whether the service is loaded and running.
pub fn status(runner: &dyn Runner) -> Result<String, PlatformError> {
    if cfg!(target_os = "macos") {
        status_launchd(runner)
    } else if cfg!(target_os = "linux") {
        status_systemd(runner)
    } else {
        Err(PlatformError::Unsupported)
    }
}

/// The `Info.plist` of the app bundle that wraps the `lar` binary on macOS.
///
/// macOS only asks for, and remembers, Local Network permission for a program inside an app
/// bundle with a fixed bundle identifier. A bare binary started by launchd is denied without a
/// prompt and its connections to LAN devices fail with "No route to host".
pub fn app_info_plist() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n<dict>\n\
\t<key>CFBundleIdentifier</key>\n\t<string>{SERVICE_LABEL}</string>\n\
\t<key>CFBundleName</key>\n\t<string>Lar</string>\n\
\t<key>CFBundleExecutable</key>\n\t<string>lar</string>\n\
\t<key>CFBundlePackageType</key>\n\t<string>APPL</string>\n\
\t<key>CFBundleShortVersionString</key>\n\t<string>{v}</string>\n\
\t<key>CFBundleVersion</key>\n\t<string>{v}</string>\n\
\t<key>LSUIElement</key>\n\t<true/>\n\
\t<key>NSLocalNetworkUsageDescription</key>\n\
\t<string>Lar controls fans, heaters and the router on your home network.</string>\n\
</dict>\n</plist>\n",
        v = env!("CARGO_PKG_VERSION")
    )
}

/// Where the app bundle goes: `~/Applications/Lar.app`.
pub fn app_bundle_path(home: &Path) -> PathBuf {
    home.join("Applications/Lar.app")
}

/// Builds `~/Applications/Lar.app` around a copy of `exe`, signs it, and returns the copy's path.
fn build_app_bundle(
    exe: &Path,
    home: &Path,
    runner: &dyn Runner,
) -> Result<PathBuf, PlatformError> {
    let app = app_bundle_path(home);
    let bin_dir = app.join("Contents/MacOS");
    fs::create_dir_all(&bin_dir)?;
    fs::write(app.join("Contents/Info.plist"), app_info_plist())?;
    let bin = bin_dir.join("lar");
    // Never copy over a signed binary in place: the next exec of it gets SIGKILLed.
    remove_if_exists(&bin)?;
    fs::copy(exe, &bin)?;
    let app_arg = app.to_string_lossy();
    check(
        "codesign",
        runner.run("codesign", &["--force", "--sign", "-", &app_arg])?,
    )?;
    Ok(bin)
}

/// macOS: builds the app bundle, writes `~/Library/LaunchAgents/<label>.plist` that runs the
/// bundle's binary, and bootstraps it into the user's GUI domain.
pub fn install_launchd(
    spec: &ServiceSpec,
    home: &Path,
    runner: &dyn Runner,
) -> Result<PathBuf, PlatformError> {
    let spec = &ServiceSpec {
        exe: build_app_bundle(&spec.exe, home, runner)?,
        config_dir: spec.config_dir.clone(),
        log_file: spec.log_file.clone(),
    };
    let plist = plist_path(home);
    if let Some(dir) = plist.parent() {
        fs::create_dir_all(dir)?;
    }
    // launchd does not create the log directory, and a missing one makes the job fail at spawn.
    if let Some(dir) = spec.log_file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&plist, launchd_plist(spec))?;

    let target = service_target(runner)?;
    // Reinstalling over a loaded agent would fail with "already bootstrapped", so unload first.
    let _ = runner.run("launchctl", &["bootout", &target]);
    let plist_arg = plist.to_string_lossy();
    let domain = gui_domain(runner)?;
    let mut result = runner.run("launchctl", &["bootstrap", &domain, &plist_arg])?;
    if result.0 != 0 {
        // Right after a bootout, launchd often answers "Bootstrap failed: 5" while it is still
        // tearing the old job down; one retry a moment later succeeds.
        std::thread::sleep(std::time::Duration::from_secs(2));
        result = runner.run("launchctl", &["bootstrap", &domain, &plist_arg])?;
    }
    check("launchctl bootstrap", result)?;
    Ok(plist)
}

/// macOS: boots the agent out (if loaded) and deletes its plist and app bundle.
pub fn uninstall_launchd(home: &Path, runner: &dyn Runner) -> Result<(), PlatformError> {
    // Not loaded is fine; the goal is that it ends up unloaded.
    let _ = runner.run("launchctl", &["bootout", &service_target(runner)?]);
    remove_if_exists(&plist_path(home))?;
    match fs::remove_dir_all(app_bundle_path(home)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// macOS: reads `launchctl print gui/<uid>/<label>`.
pub fn status_launchd(runner: &dyn Runner) -> Result<String, PlatformError> {
    let (code, out) = runner.run("launchctl", &["print", &service_target(runner)?])?;
    Ok(parse_launchctl_print(code, &out))
}

/// Linux: writes `~/.config/systemd/user/lar.service` and enables it now.
pub fn install_systemd(
    spec: &ServiceSpec,
    home: &Path,
    runner: &dyn Runner,
) -> Result<PathBuf, PlatformError> {
    let unit = unit_path(home);
    if let Some(dir) = unit.parent() {
        fs::create_dir_all(dir)?;
    }
    if let Some(dir) = spec.log_file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&unit, systemd_unit(spec))?;
    check(
        "systemctl daemon-reload",
        runner.run("systemctl", &["--user", "daemon-reload"])?,
    )?;
    check(
        "systemctl enable",
        runner.run("systemctl", &["--user", "enable", "--now", SYSTEMD_UNIT])?,
    )?;
    // Without lingering, a user service starts at login rather than at boot; the CLI prints
    // the `loginctl enable-linger` hint.
    Ok(unit)
}

/// Linux: disables and stops the unit, deletes its file.
pub fn uninstall_systemd(home: &Path, runner: &dyn Runner) -> Result<(), PlatformError> {
    let _ = runner.run("systemctl", &["--user", "disable", "--now", SYSTEMD_UNIT]);
    remove_if_exists(&unit_path(home))?;
    check(
        "systemctl daemon-reload",
        runner.run("systemctl", &["--user", "daemon-reload"])?,
    )
}

/// Linux: reads `systemctl --user status lar`.
pub fn status_systemd(runner: &dyn Runner) -> Result<String, PlatformError> {
    let (code, out) = runner.run("systemctl", &["--user", "status", SYSTEMD_UNIT])?;
    Ok(parse_systemctl_status(code, &out))
}

/// Turns `launchctl print` output into `running (pid N)`, `stopped` or `not installed`.
///
/// Only the job's own attributes count: they sit one tab deep, while nested blocks (such as
/// `endpoints`) are indented further and have `state` lines of their own.
fn parse_launchctl_print(code: i32, out: &str) -> String {
    if code != 0 {
        return "not installed".into();
    }
    let mut state = None;
    let mut pid = None;
    for line in out.lines() {
        let Some(attr) = line
            .strip_prefix('\t')
            .filter(|l| !l.starts_with(char::is_whitespace))
        else {
            continue;
        };
        if let Some(v) = attr.strip_prefix("state = ") {
            state = Some(v.trim());
        } else if let Some(v) = attr.strip_prefix("pid = ") {
            pid = v.trim().parse::<u32>().ok();
        }
    }
    match (state, pid) {
        (Some("running"), Some(pid)) => format!("running (pid {pid})"),
        _ => "stopped".into(),
    }
}

/// Turns `systemctl --user status` output into the same three answers.
fn parse_systemctl_status(code: i32, out: &str) -> String {
    // Exit 4 means the unit doesn't exist; a loaded-but-missing unit also says so in the text.
    if code == 4 || out.contains("could not be found") || out.contains("Loaded: not-found") {
        return "not installed".into();
    }
    let active = out
        .lines()
        .any(|l| l.trim_start().starts_with("Active: active (running)"));
    let pid = out.lines().find_map(|l| {
        l.trim_start()
            .strip_prefix("Main PID:")
            .and_then(|r| r.split_whitespace().next())
            .and_then(|p| p.parse::<u32>().ok())
    });
    match (active, pid) {
        (true, Some(pid)) => format!("running (pid {pid})"),
        _ => "stopped".into(),
    }
}

fn plist_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{SERVICE_LABEL}.plist"))
}

fn unit_path(home: &Path) -> PathBuf {
    home.join(".config/systemd/user")
        .join(format!("{SYSTEMD_UNIT}.service"))
}

/// Where stdout and stderr go: next to the log file, so one directory holds everything.
fn stdio_log(spec: &ServiceSpec) -> PathBuf {
    spec.log_file
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("lar.stdio.log")
}

/// `gui/<uid>`, with the uid from `id -u`.
fn gui_domain(runner: &dyn Runner) -> Result<String, PlatformError> {
    let (code, out) = runner.run("id", &["-u"])?;
    check("id -u", (code, out.clone()))?;
    Ok(format!("gui/{}", out.trim()))
}

/// `gui/<uid>/<label>`.
fn service_target(runner: &dyn Runner) -> Result<String, PlatformError> {
    Ok(format!("{}/{SERVICE_LABEL}", gui_domain(runner)?))
}

fn check(command: &str, (code, output): (i32, String)) -> Result<(), PlatformError> {
    if code == 0 {
        Ok(())
    } else {
        Err(PlatformError::Command {
            command: command.into(),
            code,
            output: output.trim().into(),
        })
    }
}

fn remove_if_exists(path: &Path) -> Result<(), PlatformError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// Quotes one `ExecStart=` word: systemd splits on spaces unless quoted, and expands `%` specifiers
/// and `$` variables even inside quotes.
fn systemd_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

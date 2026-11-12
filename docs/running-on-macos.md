# Running Lar as a service on macOS

Lar runs as a launchd user agent named `dev.lar.hub`. The agent does not start the `lar` binary directly. It starts the copy inside the app bundle `~/Applications/Lar.app`.

## Why there is an app bundle

macOS controls access to devices on the home network (Dyson fans, the Deco router) with the Local Network privacy setting. macOS can only show a prompt for this setting, and remember the answer, for a program with a stable identity. A bare `lar` binary started by launchd has no such identity. macOS blocks it without a prompt, even when a "lar" switch shows as on. Connections to LAN devices then fail with `No route to host (os error 65)`. Cloud services such as Home Connect and ntfy still work, so the problem can look partial.

The bundle has the bundle identifier `dev.lar.hub` and a Local Network usage description. The launch agent names the bundle in `AssociatedBundleIdentifiers`. With this setup, the permission stays in place when Lar is rebuilt and installed again.

## Install or upgrade

1. Check the config: `lar check --config "$HOME/Library/Application Support/Lar"`.
2. Build: `cargo build --release -p lar`.
3. Replace the binary on your PATH. Remove the old file first, then copy the new one. Copying over a signed binary in place makes macOS kill its next run.

   ```bash
   rm ~/.local/bin/lar && cp target/release/lar ~/.local/bin/lar
   ```

4. Install the service:

   ```bash
   lar service install --config "$HOME/Library/Application Support/Lar"
   ```

   This command does these steps:
   - It copies the binary into `~/Applications/Lar.app/Contents/MacOS/lar` and writes the bundle's `Info.plist`.
   - It signs the bundle with an ad-hoc signature (`codesign --force --sign -`).
   - It writes `~/Library/LaunchAgents/dev.lar.hub.plist` and loads the agent.

   If loading fails with `Bootstrap failed: 5`, the command tries once more. If it still fails, run:

   ```bash
   launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.lar.hub.plist
   ```

5. Check that LAN devices connect. The log at `~/Library/Logs/Lar/lar.log` should show `connected to Dyson` for each fan.

## Give Local Network permission (first install, or if it is lost)

macOS does not show the prompt to a program that launchd starts. To get the prompt, start the app once as a normal app:

1. Stop the service:

   ```bash
   launchctl bootout gui/$(id -u)/dev.lar.hub
   ```

2. Open the app with the same arguments as the service:

   ```bash
   open -n ~/Applications/Lar.app --args serve --config "$HOME/Library/Application Support/Lar" --log-file "$HOME/Library/Logs/Lar/lar.log"
   ```

3. When macOS asks whether Lar may find devices on your local network, click **Allow**.
4. Stop the app that you opened (`pkill -f Lar.app/Contents/MacOS/lar`), then start the service again:

   ```bash
   launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.lar.hub.plist
   ```

The setting appears as **Lar** under System Settings → Privacy & Security → Local Network.

## Remove

`lar service uninstall` stops the agent and deletes both the launch agent file and `~/Applications/Lar.app`.

## Troubleshooting

- **`No route to host` to LAN devices:** do the permission steps above. A test from Terminal or from Claude's shell proves little, because those programs have their own Local Network permission.
- **Restart the service:** `launchctl kickstart -k gui/$(id -u)/dev.lar.hub`.
- **Service status:** `lar service status`.

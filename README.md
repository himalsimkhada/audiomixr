# AudioMixr

Drag apps between audio channels on Windows. Each channel (Game, Chat, Media,
Aux) has its own volume, mute and output device.

No audio passes through AudioMixr. It only tells Windows where each app should
play and how loud, so there is no virtual driver to install.

## Build and run

On Windows, with [Rust](https://rustup.rs) installed:

    cargo run --release

From a Mac with `mingw-w64` installed, as used for releases:

    ./build-windows.sh

To release, raise the version in `Cargo.toml`, build, and attach both files from
`dist` to a full GitHub release tagged like `v1.2.3`. "Check for updates"
then finds it. Pre-releases are not picked up.

On anything other than Windows, `cargo run` opens the window with pretend apps.
Run the tests with `cargo test`. To see what the window looks like, set
`AUDIOMIXR_SCREENSHOTS` to an existing folder first and the tests save pictures there.

## Good to know

- AudioMixr has to be running to catch newly started apps. With "Show in tray" on,
  closing the window keeps it running; right-click the tray icon to quit.
- A channel scales each app's own volume: an app at 80% on a channel at 50%
  plays at 40%.
- Drag an app back to the tray at the bottom to restore its original volume and the
  Windows default output. Do this before you stop using AudioMixr, because
  Windows remembers the output of each app.
- Apps appear once they open a sound stream, so start playing something first.
- If an app has its own output setting, set it to "Default" there. Some apps
  only move after a restart.
- Moving apps uses the interface behind Windows' own Volume mixer page, which
  Microsoft does not document. A Windows update could break it.
- AudioMixr only looks for a new version when you press "Check for updates" on the
  settings page. It then installs it, and "Restart now" switches to it. It has to
  be in a folder you can write to, so not Program Files.
- "Start with Windows" adds a shortcut to your Startup folder. Turning it off
  deletes the shortcut.
- Settings are in `%APPDATA%\AudioMixr\config.json`.

## Code

| File | What it does |
|---|---|
| `src/model.rs` | Channels, saved app choices, settings file |
| `src/engine.rs` | Decides what to change so Windows matches the settings |
| `src/windows_audio.rs` | All the Windows calls |
| `src/app_info.rs` | App names and icons from Windows |
| `src/worker.rs` | Background thread that runs the engine |
| `src/ui.rs` | The window |
| `src/app.rs` | Closing to the tray, quitting, restarting |
| `src/window.rs` | A plain window that draws only when something changed |
| `src/raster.rs` | Draws the window without a graphics driver, to save memory |
| `src/desktop_windows.rs` | Tray icon, startup shortcut, single running copy |
| `src/updater.rs` | Installs new versions from GitHub |
| `src/theme.rs` | Colours, fonts and symbols |
| `src/demo_audio.rs` | Pretend apps for other systems and tests |

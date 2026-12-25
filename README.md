# AudioMixr

Drag apps between audio channels on Windows. Each channel (Game, Chat, Media,
Aux, or your own) has its own volume, mute and output device.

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
- Default covers every app you haven't put on a channel. Its volume and mute change
  only those apps, not the main Windows volume, and they keep their output.
  Its dropdown changes the default output for all of Windows.
- Drag an app back to Default to restore the Windows default output, and its
  original volume if Default is at 100%. Do this before you stop using AudioMixr, because
  Windows remembers the output of each app.
- Apps appear once they open a sound stream, so start playing something first.
- If an app has its own output setting, set it to "Default" there. Some apps
  only move after a restart.
- Moving apps and changing the default output use the interfaces behind Windows'
  own sound settings, which Microsoft does not document. A Windows update could
  break them.
- AudioMixr only looks for a new version when you press "Check for updates" on the
  settings page, and only downloads it when you then press "Update". "Restart now"
  switches to it. It has to be in a folder you can write to, so not Program Files.
- Apps on a channel stay in the list, greyed out, while they are closed. Turn off
  "Show closed apps" in the settings to hide them; their channel is still remembered.
- The lines beside playing apps follow their sound. In the settings you can turn
  them off, or have them move only while the window is in front.
- If AudioMixr uses more CPU than you expect, or the lines pause, turn on "Log" in
  the settings. It notes how often AudioMixr checks, moves apps and redraws, how long
  that takes and when the lines paused, in `%APPDATA%\AudioMixr\log.txt`. It has no
  app, device or file names in it and is never sent anywhere.
- "Edit channels" renames, adds and removes channels, up to eight. A removed channel's
  apps go back to Default.
- There you can also give each channel a shortcut that mutes it from anywhere. None is
  set at first. AudioMixr asks Windows for exactly those keys, as many apps do, and
  sees nothing else you type. While AudioMixr runs, other apps don't get those keys.
- "Start with Windows" adds AudioMixr to the list of programs that Windows starts for
  you, which Task Manager also shows. Turning it off removes it at once.
- Settings are in `%APPDATA%\AudioMixr\config.json`.

## Code

| File | What it does |
|---|---|
| `src/model.rs` | Channels, saved app choices, settings file |
| `src/engine.rs` | Decides what to change so Windows matches the settings |
| `src/windows_audio.rs` | All the Windows calls |
| `src/app_info.rs` | App names and icons from Windows |
| `src/worker.rs` | Background thread that runs the engine |
| `src/meters.rs` | The lines that move with each app's sound |
| `src/activity.rs` | The optional log of how busy AudioMixr is |
| `src/shortcut.rs` | Key combinations that mute a channel |
| `src/ui.rs` | The window |
| `src/app.rs` | Closing to the tray, quitting, restarting |
| `build.rs`, `assets/icon.ico` | The icon of `AudioMixr.exe` |
| `src/window.rs` | A plain window that draws only when something changed |
| `src/raster.rs` | Draws the window without a graphics driver, to save memory |
| `src/desktop_windows.rs` | Tray icon, starting with Windows, shortcut keys, single running copy |
| `src/updater.rs` | Installs new versions from GitHub |
| `src/theme.rs` | Colours, fonts and symbols |
| `src/demo_audio.rs` | Pretend apps for other systems and tests |

## License

Copyright (C) 2026 Himal Simkhada

AudioMixr is free software under the [GNU GPL, version 3](LICENSE). You may use,
change and share it. If you share a changed version, you must share its source
code under the same license. It comes with no warranty.

The font is [Inter](https://github.com/rsms/inter), under the
[SIL Open Font License](assets/Inter-LICENSE.txt).

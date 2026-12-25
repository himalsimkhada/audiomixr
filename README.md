# AudioMixr

Drag apps between audio channels on Windows. Each channel (Game, Chat, Media,
Aux) has its own volume, mute and output device.

No audio passes through AudioMixr. It only tells Windows where each app should
play and how loud, so there is no virtual driver to install.

## Build and run

On Windows, with [Rust](https://rustup.rs) installed:

    cargo run --release

From a Mac with `mingw-w64` installed:

    cargo build --release --target x86_64-pc-windows-gnu

On anything other than Windows, `cargo run` opens the window with pretend apps.
Run the tests with `cargo test`. To see what the window looks like, set
`AUDIOMIXR_SCREENSHOTS` to an existing folder first and the tests save pictures there.

## Good to know

- AudioMixr has to be running (minimised is fine) to catch newly started apps.
  It looks for them once a second.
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
| `src/theme.rs` | Colours, fonts and symbols |
| `src/demo_audio.rs` | Pretend apps for other systems and tests |

# app/: the menu bar app

Read the root [AGENTS.md](../AGENTS.md) first. This is the Tauri 2 shell: a
tray menu and no window. It wires capture, the variation model, the sound
packs and the audio engine together.

- `src/main.rs`: the tray menu, the wiring, and `open()`, which opens a file
  or URL with the desktop's default app. Release builds on Windows have no
  console window (`windows_subsystem`).
- `src/config.rs`: `~/.config/keymesh/config.toml`. It is read leniently,
  field by field, so one bad value doesn't discard the rest. Keep it that
  way.
- `src/packs.rs`: embeds `../packs` with `include_dir!` and builds the
  catalog from `packs/catalog.toml`.
- The version in `tauri.conf.json` and `Cargo.toml` is written by
  release-please. Don't edit it by hand.
- The UI is the owner's own flow (Angular), in `ui/` when it arrives. Add
  Tauri commands and events for it to call. Don't design screens here.
- On macOS, started from a terminal, the Input Monitoring permission goes to
  the terminal app, not to keymesh.

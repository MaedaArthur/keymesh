# keymesh

Mechanical keyboard sounds that feel organic. Every keystroke — press and
release — is shaped by which key you hit, how long you paused, and how fast
you're typing, so no two strokes sound exactly alike.

Design: [`docs/design/2026-11-29-keymesh-design.md`](docs/design/2026-11-29-keymesh-design.md).

## Status

v0.2.1, macOS only. Menu bar app with one built-in switch (Cream, linear); more
packs can go in `~/.config/keymesh/packs/<name>/`. Settings live in
`~/.config/keymesh/config.toml`.

Near-simultaneous keys fuse, fast repeats of one key get lighter, levels are
calibrated across keys, sounds sit left or right like the keys do, and every
sound fades in and out. The menu shows the output's delay and warns about
wireless headphones (~200 ms on Bluetooth, which no app can remove).

## Run it

Needs Rust (stable) on macOS 13+.

```sh
cargo run --release -p keymesh
```

A keycap icon appears in the menu bar. The first time, macOS asks for
**Input Monitoring** — when launched from a terminal, the permission goes to
the terminal app. Once granted, keymesh starts listening on its own.

From the menu: sound on/off, volume, switch, open/reload the config, quit.

## Listen without typing

The lab renders typing sequences to WAV, each one twice: with the variation
model and without it (`-flat`), for A/B listening.

```sh
cargo run -p keymesh-lab            # writes lab-out/*.wav
afplay lab-out/sentence.wav
afplay lab-out/sentence-flat.wav
```

Output is stereo. Scenarios (`--scenario <name>`): `sentence`, `burst`,
`pauses`, `held`, `rollover` (keys overlapping), `chord` (3–5 keys within
20 ms), `repeat` (one key, two fingers). To render your own timing, pass
`--timings file.csv` with lines of `class,id,press_ms,release_ms` (`id` is a
macOS key code).

```sh
cargo run -p keymesh-lab -- --config ~/.config/keymesh/config.toml  # hear your settings
cargo run -p keymesh-lab -- --pack packs/cream --analyze            # level calibration
```

## Record your own keyboard

```sh
cargo run --release -p keymesh-record -- my-board
```

Put the mic near the keyboard. It measures the room, then asks for some
letters, Space, Enter, Backspace and Shift, one at a time. It cuts each press
and release, drops silent, distorted or double hits, keeps the most
consistent takes and writes `~/.config/keymesh/packs/my-board`. Needs Input
Monitoring and Microphone for the terminal you run it from.

## Tuning

Every rule (space boost, pause boost, burst softening, drift, tremor, release,
fusion, same-key repeats) and the sound mapping (intensity, fusion/repeat
levels, stereo width) are in `config.toml`. Edit, then pick
**Reload config**. Run with `RUST_LOG=keymesh=debug` to print each stroke's
intensity.

## Layout

| Path | What |
|---|---|
| `crates/variation` | The model: key events → strokes. Pure logic. |
| `crates/sound` | Packs, intensity → voice mapping, mixer. |
| `crates/engine` | Realtime audio output (cpal). |
| `crates/capture` | Global key listening (macOS event tap). |
| `crates/lab` | WAV renderer for listening tests. |
| `crates/record` | Records your keyboard into a pack. |
| `app` | Tauri 2 menu bar app. |
| `packs/cream` | Default pack (from kbsim, MIT — see its LICENSE). |

## License

[MIT](LICENSE). The Cream recordings come from
[kbsim](https://github.com/tplai/kbsim) by Thomas Lai, also MIT.

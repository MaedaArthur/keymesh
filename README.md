# keymesh

Mechanical keyboard sounds that feel organic. Every keystroke — press and
release — is shaped by which key you hit, how long you paused, and how fast
you're typing, so no two strokes sound exactly alike.

Design: [`docs/design/2026-11-29-keymesh-design.md`](docs/design/2026-11-29-keymesh-design.md).

## Status

v0.2.1, macOS only. Menu bar app with 14 built-in switches; the menu shows a
lineup of 10 (`packs/lineup.toml`) and keeps the rest under *More switches*.
Your own packs go in `~/.config/keymesh/packs/<name>/`. Settings live in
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
| `packs/` | Built-in switches (each with its LICENSE) and the menu lineup. |
| `tools/` | Pack importers. |

## Switches

| Family | Lineup | More switches |
|---|---|---|
| Linear | Cream, MX Red, Black Ink, Alpaca | MX Black, Red Ink, Tealios |
| Tactile | Holy Panda, MX Brown | |
| Clicky | MX Blue, Box Navy | Alps Blue |
| Iconic | Buckling Spring (Model M), Topre | |

Every pack is brought to the same loudness on load; clicky switches and the
Model M sit a little louder on purpose (`level_db` in their `pack.toml`).

Sources: [kbsim](https://github.com/tplai/kbsim) by Thomas Lai (MIT) for all
but MX Red, which comes from [Mechvibes](https://github.com/hainguyents13/mechvibes)
by Hải Nguyễn (MIT; the author confirmed it covers the recordings in
[#120](https://github.com/hainguyents13/mechvibes/issues/120)). Each pack folder
carries its license. `tools/import_mechvibes.py` imports other Mechvibes packs
whose license covers the audio.

## License

[MIT](LICENSE). Sound recordings: see *Switches* above.

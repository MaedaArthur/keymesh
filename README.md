# keymesh

**Make time at your computer feel calmer.**

A computer can be more than a tool you push through. keymesh turns the hours
you spend at it into a small ritual: a keyboard that sounds alive under your
fingers, a soft background to settle into, and nothing extra to think about.
Less noise in your head, more room to focus. Relaxing, satisfying, yours.

It starts with the keyboard: mechanical keyboard sounds that feel organic.
Every keystroke — press and release — is shaped by which key you hit, how
long you paused, and how fast you're typing, so no two strokes sound exactly
alike.

And it's meant to be made together. Every keyboard sounds a little
different, and anyone can record theirs, tune a switch, or build a new sound
and share it back, so the library grows with the people who use it. The best
sounds in keymesh should one day come from its users.

Mouse and trackpad clicks get the same treatment (turn on *Click sounds* in
the menu). Where it's going: background sounds (rain, a café, a fireplace)
and music you can change from the notch at the top of a MacBook screen,
expanded into a small control strip.

Design: [`docs/design/2026-11-29-keymesh-design.md`](docs/design/2026-11-29-keymesh-design.md).
What comes next: [`docs/next-steps.md`](docs/next-steps.md).

## Status

v0.4 on macOS; Linux and Windows are new and not yet tried on real
machines (see *Linux* and *Windows*). Menu bar app with 24 built-in switches grouped by how they sound —
*Creamy*, *Thocky*, *Clacky*, *Clicky*, *Quiet* (`packs/catalog.toml`) —
rather than by name.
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

From the menu: sound on/off, click sounds for the mouse and trackpad, volume,
switch, open/reload the config, quit.

## Linux

New, not yet tried on a real Linux desktop: please report what works.
Works under Wayland and X11: keymesh reads the input devices directly
(`/dev/input`), which needs your user in the `input` group.

**1. Build dependencies**

```sh
# Debian / Ubuntu / Mint / Pop!_OS
sudo apt install build-essential pkg-config libasound2-dev libwebkit2gtk-4.1-dev \
  libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev
# Fedora
sudo dnf install gcc pkgconf alsa-lib-devel webkit2gtk4.1-devel gtk3-devel \
  libappindicator-gtk3-devel librsvg2-devel libxdo-devel openssl-devel
# Arch / Manjaro
sudo pacman -S --needed base-devel alsa-lib webkit2gtk-4.1 gtk3 \
  libayatana-appindicator librsvg xdotool openssl
```

And Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`.

**2. Keyboard access**

```sh
sudo usermod -aG input $USER
```

Then log out and back in (or reboot). `groups` should now list `input`.

**3. Run**

```sh
git clone https://github.com/MaedaArthur/keymesh && cd keymesh
RUST_LOG=info cargo run --release -p keymesh
```

The log lists the devices it found (`capture: Keyboard …`, `capture:
Pointer(Trackpad) …`). A keycap icon appears in the tray. On GNOME the tray
needs the *AppIndicator and KStatusNotifierItem Support* extension; KDE,
Cinnamon, XFCE and others show it as is.

**What to check**

1. Typing makes sound, with no noticeable lag (on speakers or wired
   headphones).
2. Shift, Ctrl, Alt and Super play a press when going down and a release
   when coming up.
3. Holding a key plays one press, not a stream of them.
4. *Click sounds ▸ On*, then a mouse click and a touchpad click each play
   their own sound (the touchpad's is a soft pop). Tapping the touchpad
   doesn't click: only a real press of it does.
5. Unplugging and replugging a USB keyboard keeps working within ~2 s.
6. Switching *Switch ▸* packs and *Volume* takes effect at once.

If there is no sound at all, check the log for `audio:` lines (the output
device it picked) and `capture:` lines (the devices it can read).

## Windows

New, not yet tried on a real Windows PC: please report what works.
Windows 10 or 11, 64-bit. No permission to grant.

**Easiest: the ready-made `.exe`.** Open the latest green run under
[Actions › CI](https://github.com/MaedaArthur/keymesh/actions/workflows/ci.yml)
(signed in to GitHub), download **keymesh-windows-x86_64**, unzip, and run
`keymesh.exe`. It isn't code-signed, so Windows may say *Windows protected
your PC*: click **More info › Run anyway**. A console window opens next to
it with the log; leave it open while testing (closing it quits keymesh).

**Or build it:** install [Rust](https://rustup.rs) (it offers the Visual
Studio Build Tools with *Desktop development with C++*; accept), then:

```powershell
git clone https://github.com/MaedaArthur/keymesh; cd keymesh
$env:RUST_LOG="info"; cargo run --release -p keymesh
```

A keycap icon appears in the notification area by the clock (it may hide
under the ^ arrow). Settings live in `%APPDATA%\keymesh\config.toml`.

**What to check**

1. Typing makes sound, with no noticeable lag (on speakers or wired
   headphones).
2. Shift, Ctrl, Alt (and AltGr) and the Windows key play a press going down
   and a release coming up.
3. Holding a key plays one press, not a stream of them.
4. *Click sounds ▸ On*, then mouse clicks make sound. A touchpad plays the
   mouse's sound for now (Windows doesn't say which device clicked).
5. Typing inside an app run as administrator stays silent: a Windows limit
   for apps that aren't admin themselves.
6. Switching *Switch ▸* packs and *Volume* takes effect at once.

If there is no sound at all, the console shows `audio:` lines (the output
device it picked) and any warnings.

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
| `packs/` | Built-in switches (each with its LICENSE) and `catalog.toml`, which sorts them into categories by sound. |
| `tools/` | Pack importers. |

## Switches

The menu sorts switches by how they sound, not by name:

| Category | Sounds like | Switches |
|---|---|---|
| Creamy | Smooth, soft and easy on the ears | Cream, Feather, MX Red, Holy Panda, Black Ink |
| Thocky | Deep, round and muted | Topre, Tealios, Red Ink, MX Brown PBT |
| Clacky | Bright and sharp, plastic on plastic | Alpaca, MX Black, Crisp, MX Brown, MX Brown ABS, Vintage 1986 |
| Clicky | A crisp click on every key | MX Blue, MX Blue ABS, Box Navy, Alps Blue, Buckling Spring, Typewriter |
| Quiet | Soft and low, like a laptop | Mac Keyboard, MacBook Pro, Office Keyboard |

Every pack is brought to the same loudness on load; clicky switches and the
Model M sit a little louder on purpose (`level_db` in their `pack.toml`).

Sources: [kbsim](https://github.com/tplai/kbsim) by Thomas Lai (MIT), and the
Cherry MX packs of [Mechvibes](https://github.com/hainguyents13/mechvibes) by
Hải Nguyễn (MIT; the author confirmed it covers the recordings in
[#120](https://github.com/hainguyents13/mechvibes/issues/120)). Each pack
folder carries its license. Mac Keyboard, MacBook Pro, Typewriter, Vintage
1986 and Office Keyboard are cut from CC0 recordings on Freesound with
`keymesh-pack slice`; Feather is MX Red softened with `keymesh-pack soften`;
Crisp is MX Black voiced halfway toward a typing video (measured, never
copied) with `keymesh-pack match-voice`, then shortened with
`keymesh-pack tighten`.

## Share a sound

keymesh is collaborative by design: the switch library is meant to grow from
what people record and build. To add one:

1. **Record it** with `keymesh-record` (above), or bring a pack you made: a
   folder with `pack.toml` and its WAVs. `keymesh-pack import-mechvibes`
   converts a Mechvibes pack.
2. **Check it** sounds clean: `keymesh-pack describe <pack>` (brightness,
   weight, decay) and `keymesh-pack tail` on a lab render (no glassy ring, no
   clipping). Listen to it in the lab against a switch you know.
3. **License it** so others can use it: add a `LICENSE` to the folder. Your
   own recording can be MIT or CC0; anything else needs a license that allows
   redistribution (CC0, CC-BY, MIT). No ripped or "no license" audio.
4. **Open a pull request** adding `packs/<id>/` and placing it in one
   category of `packs/catalog.toml` — by how it sounds. The tests check every
   pack loads and sits in exactly one category.

Keep the menu calm: a new sound should be clearly different from the ones in
its category, or better than the one it replaces.

## License

[MIT](LICENSE). Sound recordings: see *Switches* above.

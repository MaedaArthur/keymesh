<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/logo-light.svg">
  <img alt="keymesh" src="docs/assets/logo-light.svg" width="300">
</picture>

**Make time at your computer feel calmer.**

keymesh plays mechanical keyboard sounds as you type, and mouse and trackpad
clicks too if you want them. Each stroke changes with the key you hit, how
long you paused and how fast you type, so no two sound quite the same. It
lives in the menu bar or tray and stays out of the way. keymesh is the easiest
way to larp mechanical keyboards.

[![CI](https://github.com/MaedaArthur/keymesh/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/MaedaArthur/keymesh/actions/workflows/ci.yml)
[![Release](https://github.com/MaedaArthur/keymesh/actions/workflows/release.yml/badge.svg)](https://github.com/MaedaArthur/keymesh/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
![Platforms: macOS | Linux | Windows](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey)

[Platforms](#platform-support) · [Install](#install) · [Using it](#using-it) · [Switches](#switches) · [FAQ](#faq) · [Build from source](#build-from-source) · [Contributing](#contributing)

<!-- A short demo video (with sound) could go here later. GitHub plays an
     .mp4 dropped into the README editor; a GIF can't carry audio. -->

</div>

> [!NOTE]
> **Status: 0.1.0, the first public release.** keymesh was built on macOS
> and has been tried by hand there. The Linux and Windows versions build and
> pass their tests in CI on every commit, but nobody has run them on a real
> machine yet. If you do, please
> [open an issue](https://github.com/MaedaArthur/keymesh/issues) and say
> what worked and what didn't.

## Platform support

| | Keyboard sounds | Mouse clicks | Trackpad clicks | Tried on a real machine |
|---|---|---|---|---|
| **macOS 13+** | ✅ | ✅ | ✅ | ✅ |
| **Linux** (Wayland and X11) | ✅ | ✅ | ✅ | ✅ |
| **Windows 10 and 11** (64-bit) | 🧪 | 🧪 | 🧪 plays the mouse sound | not yet |

✅ works, tried on real hardware · 🧪 built and tested in CI, waiting for
its first run on a real machine. On Windows a touchpad click plays the mouse
sound for now, because Windows doesn't say which device clicked.

## Why keymesh

- Press and release are separate sounds. Space and Enter land a little
  heavier, a pause makes the next key stronger, and fast bursts get lighter.
- The switches are grouped by how they sound, and their levels are
  evened out across keys and packs.
- keymesh has no network code and doesn't store what you type.
- Anyone can record their own keyboard and add it to the library.

## Install

**macOS and Linux**

```sh
curl -fsSL https://raw.githubusercontent.com/MaedaArthur/keymesh/main/install.sh | bash
```

**Windows** (PowerShell)

```powershell
irm https://raw.githubusercontent.com/MaedaArthur/keymesh/main/install.ps1 | iex
```

keymesh then starts in the background. Look for the keycap icon in the menu
bar or tray. No terminal needs to stay open.

### What the installer does

- **macOS:** puts `keymesh.app` in `/Applications` (or `~/Applications`).
- **Debian and Ubuntu:** installs a `.deb` with `apt`. **Fedora:** an `.rpm`
  with `dnf`. **Other distros:** an AppImage in `~/.local/bin` plus a
  launcher entry.
- **Windows:** runs the per-user installer. There's no admin prompt.

Then it asks `Start keymesh at login? [Y/n]` and launches keymesh. You can
change that answer later with **Start at login** in the tray menu.

Only two steps ever use `sudo`, both on Linux: installing the `.deb` or
`.rpm` package, and adding you to the `input` group (see [Linux](#linux)).
The installer asks before it changes your groups. macOS and Windows need no
admin rights.

To update, run the same command again. What changed in each version is in
[CHANGELOG.md](CHANGELOG.md) and on the
[Releases page](https://github.com/MaedaArthur/keymesh/releases).

The script takes a few flags. Pass them after `bash -s --`:

```sh
curl -fsSL https://raw.githubusercontent.com/MaedaArthur/keymesh/main/install.sh | bash -s -- --uninstall
```

| Flag | Environment variable | What it does |
|---|---|---|
| `--yes` | `KEYMESH_YES` | Answer yes to every question |
| `--no-autostart` | `KEYMESH_NO_AUTOSTART` | Don't start keymesh at login |
| `--version vX.Y.Z` | `KEYMESH_VERSION` | Install a specific release |
| `--dry-run` | | Print what it would do and change nothing |
| `--uninstall` | `KEYMESH_UNINSTALL` | Remove keymesh, keep your config |

On Windows, set the environment variable before the command, for example
`$env:KEYMESH_UNINSTALL=1; irm https://raw.githubusercontent.com/MaedaArthur/keymesh/main/install.ps1 | iex`.

### macOS

macOS 13 or later. The first time keymesh runs, macOS asks for **Input
Monitoring**. Open System Settings › Privacy & Security › Input Monitoring
and turn keymesh on. Every app that listens to the keyboard needs this.
keymesh starts playing as soon as the permission is granted.

Builds aren't signed with a paid Apple certificate. That doesn't matter for
the `curl` install, because files downloaded that way aren't quarantined and
Gatekeeper doesn't stop them. If you download the `.dmg` by hand and macOS
refuses to open it, go to System Settings › Privacy & Security and click
**Open Anyway**.

### Linux

keymesh reads keyboards and mice straight from `/dev/input`, so it works on
both Wayland and X11. Reading those devices requires your user to be in the
`input` group. The installer offers to set this up. If you skipped that, or
keymesh opened this page because it can't hear your keyboard, run:

```sh
sudo usermod -aG input $USER
```

Then log out and back in (or reboot). `groups` should now list `input`.
Restart keymesh after that.

On GNOME the tray icon needs the
[AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/)
extension. KDE, Cinnamon, XFCE and most other desktops show it without one.

If there's still no sound, quit keymesh, start it from a terminal with
`RUST_LOG=info` set, and look at the `audio:` lines (the output device it
picked) and the `capture:` lines (the devices it can read).

### Windows

Windows 10 or 11, 64-bit. There's no permission to grant.

The icon sits in the notification area by the clock and may be hidden under
the **^** arrow. Typing inside an app that runs as administrator stays
silent: Windows doesn't pass those keys to apps that aren't admin
themselves.

If you download the setup `.exe` by hand, SmartScreen may say *Windows
protected your PC*. Click **More info › Run anyway**.

### Manual downloads

Every release on the [Releases page](https://github.com/MaedaArthur/keymesh/releases)
has a `.dmg` for macOS, a `.deb`, `.rpm` and `.AppImage` for Linux, and a
setup `.exe` for Windows. To build keymesh yourself, see
[Build from source](#build-from-source).

## Using it

Click the keycap icon to open the menu:

- **Sound on** turns everything on or off.
- **Click sounds** adds mouse and trackpad clicks (off by default) and picks
  a sound for each.
- **Volume** and **Switch** take effect at once.
- **Start at login** sets whether keymesh opens when you log in.
- **Open config file** and **Reload config** are for fine tuning.

The menu also shows the output's delay and warns you when it's high, which
usually means Bluetooth headphones (see the [FAQ](#faq)).

Settings live in `~/.config/keymesh/config.toml` on macOS and Linux, and in
`%APPDATA%\keymesh\config.toml` on Windows. The file is created with
defaults on first run. The top of it looks like this:

```toml
enabled = true
volume = 0.75
pack = "cream"          # a folder name from packs/, or one of your own

[pointer]
enabled = false         # mouse and trackpad clicks
mouse = "pointer/mouse"
trackpad = "pointer/trackpad-air"
```

Below that, `[variation]` holds the typing rules (space boost, pause boost,
burst softening, drift, tremor, release, same-key repeats) and
`[tone]` holds how they map to sound (intensity and repeat levels,
stereo width). Edit, then pick **Reload config**. Run keymesh with
`RUST_LOG=keymesh=debug` to print each stroke's intensity.

Your own packs go in `~/.config/keymesh/packs/<name>/` (on Windows,
`%APPDATA%\keymesh\packs\<name>\`) and show up under *Your packs*.

## Switches

The menu sorts the built-in switches by how they sound:

| Category | Sounds like | Switches |
|---|---|---|
| Creamy | Smooth, soft and easy on the ears | Cream, Feather, Marshmallow, MX Red, Holy Panda, Black Ink |
| Thocky | Deep, round and muted | Topre, Tealios, Red Ink, MX Brown PBT |
| Clacky | Bright and sharp, plastic on plastic | Alpaca, MX Black, Crisp, MX Brown, MX Brown ABS, Vintage 1986 |
| Clicky | A crisp click on every key | MX Blue, MX Blue ABS, Box Navy, Alps Blue, Buckling Spring, Typewriter |
| Quiet | Soft and low, like a laptop | Mac Keyboard, MacBook Pro, Office Keyboard |

Every pack is brought to the same loudness when it loads. A few are then
set a little louder or quieter on purpose (`level_db` in their
`pack.toml`).

Where the sounds come from:

- [kbsim](https://github.com/tplai/kbsim) by Thomas Lai (MIT).
- The Cherry MX packs of [Mechvibes](https://github.com/hainguyents13/mechvibes)
  by Hải Nguyễn (MIT; the author confirmed this covers the recordings in
  [#120](https://github.com/hainguyents13/mechvibes/issues/120)).
- CC0 recordings on Freesound, cut with `keymesh-pack slice`: Mac Keyboard,
  MacBook Pro, Typewriter, Vintage 1986 and Office Keyboard.
- Feather is MX Red softened with `keymesh-pack soften`. Crisp is MX Black
  voiced halfway toward a typing video with `keymesh-pack match-voice` (the
  video was measured, never copied), then shortened with
  `keymesh-pack tighten`. Marshmallow is MX Red reshaped band by band toward
  the typing in another video (measured, never copied), with takes for each
  key shape found there.

Each folder in [`packs/`](packs/) carries its own `LICENSE`.

## FAQ

<details>
<summary><b>Does keymesh record what I type?</b></summary>

No. It has to see each key press to play a sound for it, and that's all it
does with it. Nothing is written to disk and keymesh has no network code.
The one exception is debug logging, which is off unless you start keymesh
with `RUST_LOG=debug` and prints key codes to your own terminal.
</details>

<details>
<summary><b>Why is there a delay on my headphones?</b></summary>

Bluetooth audio adds about 200 ms on its own, and no app can remove it. The
menu warns you when the delay is high. Speakers and wired headphones are
instant.
</details>

<details>
<summary><b>Why does it need Input Monitoring, or the <code>input</code> group?</b></summary>

To hear key presses while another app has focus. On macOS that's what
Input Monitoring allows. On Linux, keymesh reads `/dev/input`, which only
the `input` group can open. This is also why it works on Wayland, where apps
can't watch the keyboard any other way. Windows has no such switch.
</details>

<details>
<summary><b>Can I use my own sounds?</b></summary>

Yes. Record your keyboard with `keymesh-record` (see
[below](#record-your-own-keyboard)), or convert a Mechvibes pack with
`keymesh-pack import-mechvibes`. Put the result in
`~/.config/keymesh/packs/<name>/` and it shows up under *Your packs*.
</details>

<details>
<summary><b>What's next?</b></summary>

Background sounds (rain, a café, a fireplace), and on a MacBook, music and
sound controls in a small strip that opens from the notch. See
[docs/next-steps.md](docs/next-steps.md).
</details>

## Build from source

You need [Rust](https://rustup.rs) (stable).

```sh
git clone https://github.com/MaedaArthur/keymesh && cd keymesh
cargo run --release -p keymesh
```

On macOS, when you start it from a terminal, the Input Monitoring permission
goes to the terminal app, not to keymesh.

On Linux, install the build dependencies first:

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

On Windows, the Rust installer offers the Visual Studio Build Tools with
*Desktop development with C++*. Accept it.

## Record your own keyboard

```sh
cargo run --release -p keymesh-record -- my-board
```

Put the mic near the keyboard. It measures the room, then asks for some
letters, Space, Enter, Backspace and Shift, one at a time. It cuts out each
press and release, drops silent, distorted or doubled hits, keeps the most
consistent takes, and writes `~/.config/keymesh/packs/my-board`. On macOS
the terminal you run it from needs Input Monitoring and Microphone access.

To add your sound to keymesh for everyone, see
[Adding a sound pack](CONTRIBUTING.md#adding-a-sound-pack).

## Listen without typing

The lab renders typing to WAV files, each one twice: with the variation
model and without it (`-flat`), so you can compare.

```sh
cargo run -p keymesh-lab            # writes lab-out/*.wav
afplay lab-out/sentence.wav         # macOS; use any player elsewhere
afplay lab-out/sentence-flat.wav
```

Output is stereo. Scenarios (`--scenario <name>`): `sentence`, `burst`,
`pauses`, `held`, `rollover` (keys overlapping), `chord` (3 to 5 keys within
20 ms), `repeat` (one key, two fingers). To render your own timing, pass
`--timings file.csv` with lines of `class,id,press_ms,release_ms` (`id` is a
macOS key code).

```sh
cargo run -p keymesh-lab -- --config ~/.config/keymesh/config.toml  # hear your settings
cargo run -p keymesh-lab -- --pack packs/cream --analyze            # level calibration
```

## Layout

| Path | What |
|---|---|
| `crates/variation` | The model: key events → strokes. Pure logic. |
| `crates/sound` | Packs, intensity → voice mapping, mixer. |
| `crates/engine` | Realtime audio output (cpal). |
| `crates/capture` | Global keyboard and mouse listening: event tap on macOS, evdev on Linux, low-level hooks on Windows. |
| `crates/lab` | `keymesh-lab`: renders typing to WAV for listening tests. |
| `crates/record` | `keymesh-record`: records your keyboard into a pack. |
| `crates/packtool` | `keymesh-pack`: imports, slices, softens, tightens, voices and measures packs. |
| `app` | The Tauri 2 menu bar and tray app. |
| `packs/` | Built-in switches (each with its `LICENSE`), the click sounds in `pointer/`, and `catalog.toml`, which sorts switches into categories. |

| Docs | |
|---|---|
| Design and history | [docs/design/2026-11-29-keymesh-design.md](docs/design/2026-11-29-keymesh-design.md) |
| What comes next | [docs/next-steps.md](docs/next-steps.md) |
| How to contribute | [CONTRIBUTING.md](CONTRIBUTING.md) |

## Contributing

keymesh is meant to grow with the people who use it, and the best sounds in
it should one day come from them. Bug reports, test runs on Linux and
Windows, new sound packs and code are all welcome. [CONTRIBUTING.md](CONTRIBUTING.md)
covers building, testing, the pull request flow and how to add a sound.

## License

[MIT](LICENSE). The sound recordings carry their own licenses, listed in
each `packs/` folder and summed up under [Switches](#switches).

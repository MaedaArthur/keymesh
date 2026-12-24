# keymesh — next steps

Date: 2026-11-29, candidates added 2026-11-30 · Living document: update it as items land or change.
Design and history: [`design/2026-11-29-keymesh-design.md`](design/2026-11-29-keymesh-design.md).

## Where we are (v0.4)

- Menu bar app (Rust + Tauri 2), macOS. Organic key sounds: variation by key,
  pause and speed; real releases; near-simultaneous keys fuse; stereo by key
  position (2 dB at the edges).
- **Switches in 5 categories** sorted by sound (`packs/catalog.toml`):
  Creamy, Thocky, Clacky, Clicky, Quiet. Sources: kbsim (MIT), Mechvibes'
  own Cherry MX packs (MIT, confirmed in mechvibes#120), CC0 recordings from
  Freesound. Feather is MX Red softened; Crisp is MX Black voiced toward a
  typing video and shortened; Marshmallow is MX Red reshaped band by band toward
  another.
- Every key rings about as long as a letter (0.65–1.3×, enforced on load).
- Steady timing: key-to-sound spread 0.009 ms inside keymesh (was 1.45 ms).
- Mouse and trackpad clicks (off by default): Mouse Click, Trackpad Click and
  Air (the trackpad's default), picked per device in *Click sounds*.
- Tools, all Rust: `keymesh-lab` (render and analyze), `keymesh-record`
  (record your own keyboard), `keymesh-pack` (import-mechvibes, slice,
  soften, tighten, match-voice, describe, tail).

## How we work (what the owner asked for)

- **Calm first.** Every feature should lower the load. Few choices, sorted by
  feel; quiet by default; nothing that pokes (sharp highs, a key that ends
  too soon, one ear much louder than the other).
- **Real recordings over synthesis.** Gentle EQ and a light, note-free room
  are fine; heavy low-pass, resampling, sine thumps and resonant "body"
  modes were tried and rejected (muffled "bottom of the sea", glassy ring).
- **Validate sound before delivering:** run `keymesh-pack tail` (HF ring,
  peakiness) and `keymesh-lab --analyze` (levels, ring times) against the
  previous version; check clipping. Compare by the numbers, then by ear.
- **Licenses:** only audio that allows redistribution (MIT, CC0, CC-BY with
  credit). Every pack carries its LICENSE with source and author.
- **UI is the owner's own flow** (Angular). Code here prepares what the UI
  needs (commands, events, state) but doesn't design screens.
- **Git:** every change on a branch with a pull request (since 2026-12-04);
  the owner merges. Never force-push `main`.

## Up next, in order

### 1. Decide which candidate features enter — the owner's call

Go through *Feature candidates* below (everything Clicking and Mechvibes
do) and mark each one in, later or out. The ones marked in join this list
in order; the rest move to *Later* or are dropped. Done when every row has
a decision.

### 2. Confirm mouse vs trackpad detection — small, needs one log

Clicks with touch subtype 3 are taken for the trackpad; that assumption is
unverified on real hardware.

- Owner: run `RUST_LOG=keymesh_capture=debug target/release/keymesh`, click
  the trackpad (and a mouse, if any), paste the `mouse button … subtype …
  pressure … → …` lines.
- If the trackpad shows up as `Mouse`: switch detection to another signal
  (pressure, or a recent touch/gesture event before the click, which needs a
  raw `CGEventTapCreate` mask for gesture events).
- Done when a trackpad click plays Air and a mouse click plays Mouse Click.

### 3. Better sources for Mac, MacBook Pro, Typewriter, Vintage — needs downloads

These four came from Freesound's 128 kbps mp3 previews; quiet recordings
raised ~30 dB make the mp3 artifacts audible ("grainy").

- Owner: download the originals while logged in to Freesound:
  [243630](https://freesound.org/people/Silvacine/sounds/243630/) (Mac),
  [565645](https://freesound.org/people/khenshom/sounds/565645/) (MacBook Pro),
  [550340](https://freesound.org/people/Nox_Sound/sounds/550340/) (Typewriter),
  [pack 12363](https://freesound.org/people/jim-ph/packs/12363/) (Vintage 1986).
- Re-slice with the same options (in each pack's history), compare `tail`
  and `describe` numbers, replace the packs.

### 4. A real app and one-line installers — so friends can install it

Today it runs from a terminal and the keyboard permission goes to the
terminal app.

- Bundles built by `.github/workflows/release.yml` on a `v*` tag, attached
  to a draft GitHub Release: a universal `.app` (ad-hoc signed,
  `LSUIElement`, identifier `dev.keymesh.keymesh`), `.deb`, `.rpm`,
  AppImage, and a per-user NSIS setup for Windows.
- `install.sh` (macOS, Linux) and `install.ps1` (Windows) fetch the right
  file from `releases/latest/download/`, install it, write
  `start_at_login` to the config and start keymesh. `curl` and
  `Invoke-WebRequest` set no quarantine, so no paid signing for v1.
- Start at login, as a menu option (the app reads `start_at_login`).
- Done when a friend pastes the one-liner, grants the permission once, and
  types.

### 5. Background sound (ambience)

The second half of "the computer as a calm place".

- Engine: a second bus for long looping beds with its own volume, mixed
  under the keys; seamless loops (crossfade the seam on load), fade in/out
  when switching. No variation model.
- Beds to start with (few, curated): rain, café, fireplace, forest, brown
  noise. CC0 sources, long (≥ 2 min) and clean; check loops for audible
  seams and tonal hum.
- Config `[ambience] sound`, `volume`; a menu entry until the UI exists.
- Done when a bed plays for an hour with no audible seam, and switching beds
  or keyboard packs never clicks.

### 6. Control surface for the UI and the notch

What the owner's UI (and the notch panel) will call. No screens here.

- Tauri commands: get state (switch, categories, clicks, ambience, volume,
  output device and delay), set switch, set click packs, set ambience and
  its volume, set volume, toggle sound.
- Events when state changes (from the menu, a config reload or the UI), so
  every surface stays in sync.
- Done when the menu itself is driven by the same commands and events.

### 7. The notch panel

The black notch around the camera expands on hover into a small control
strip: music, background sound, keyboard sound. On Macs without a notch, a
pill at the top center.

- Window: borderless, transparent, always on top, placed from
  `NSScreen.safeAreaInsets` / `auxiliaryTopLeftArea`, shown on hover; the UI
  inside is the owner's (Angular).
- **Music control is the open risk:** macOS 15.4 closed the private
  MediaRemote API to third-party apps. Research before promising: AppleScript
  to Music and Spotify, and how open source notch apps get "now playing"
  today. Decide what we can support reliably.

### 8. Per-app rules

- Mute or use another switch per frontmost app (e.g. silent in Zoom, a
  quiet switch in the terminal), from the frontmost app's bundle id.
- Config first (`[[apps]] bundle = "us.zoom.xos" sound = false`); the UI
  later.

## Later, in no particular order

- **The 8 switches the owner listed** (Boba U4T, Oil King, Keygeek Y2, Akko
  Cream Yellow Pro, Milky Yellow Pro, KTT Kang White V3, HMX Xinhai /
  Hyacinth V2, Box White V2): no openly licensed recordings exist. Either
  rebuild with `keymesh-pack match-voice` from sound-test videos (measured,
  not copied; needs `yt-dlp`), or record a switch tester with
  `keymesh-record`. Keep the catalog near 30 and each new sound clearly
  different from its category.
- **Mechvibes EG Oreo, Crystal Purple, Topre Purple Hybrid:** ask the
  author (on mechvibes#120) whether his grant covers them too. Outward-facing:
  only with the owner's go-ahead.
- **Tone per switch** (a brighter/darker, deeper/lighter control per pack),
  like Clicking's tone pad; the parameters already exist in `ToneConfig`.
- **Mouse wheel ticks** for wheels with notches (not trackpad scrolling,
  which macOS marks as continuous).
- **Linux:** ported (evdev capture, works on Wayland and X11; CI builds
  and tests it on Ubuntu). Waiting on a first real-desktop test with the
  checklist in the README; then packaging (`.deb` / AppImage via Tauri).
- **Windows:** ported (low-level hooks, skips injected input; CI builds,
  tests and ships a `.exe`). Waiting on testers with the README checklist.
  Next: tell a touchpad from a mouse through Raw Input, an installer
  (`.msi` via Tauri), winget or Scoop.

## Feature candidates (from Clicking and Mechvibes)

Everything the two apps that inspire keymesh do, mapped on 2026-11-30 from
their sites, docs and release notes: **Clicking** (useclicking.vercel.app,
paid, closed source, macOS + Windows) and **Mechvibes 3** (MIT, Rust,
Windows/Linux/macOS, plus mechvibes.com's pack library and editor).
Features keymesh already has are left out of the tables (see *Already
covered*).

*Suggested* is a first lean against "calm first, few choices", not a
decision: deciding is step 1 above.

### Sound and shaping

| Feature | Who has it | keymesh | Suggested |
|---|---|---|---|
| Tone pad: one 2D control, body ↔ bite and open ↔ felt, shapes any switch live; named presets (Deep thock, Creamy, Natural, Poppy, Glass clack) | Clicking | `ToneConfig` has the knobs, no control | **yes**: one control instead of more switches |
| "Playful" non-switch sounds (marimba, kalimba, bubble wrap, frogs, raygun) | Clicking | — | maybe: a soft kalimba or marimba could be calming; the joke ones aren't |
| More switches (Clicking has 48) | Clicking | 23 | maybe: only clearly different ones, keep it near 30 |
| Favorite (starred) packs shown first | Mechvibes | — | maybe, with the UI |
| Volume boost above 100% | Mechvibes | — | no: loud isn't calm, and it clips |

### Devices

| Feature | Who has it | keymesh | Suggested |
|---|---|---|---|
| Play only when headphones are on | Clicking | — | **yes**: quiet for the room by default |
| Ignore software-typed keys (IME rewrites, AutoHotkey, text expanders, password managers) | Mechvibes | on Windows (injected input is skipped); not yet on macOS/Linux | **yes**: a burst of clicks nobody typed is noise |
| Scroll-wheel tick sound | both | — | maybe: for wheels with notches only |
| Extra mouse buttons (4–8) | Mechvibes | buttons are captured, one pack plays all | has, effectively |
| Force Touch trackpad haptics on clicks, scroll or keys (3 strengths) | Clicking | — | maybe: tactile, silent, Mac only |
| Pick the output device in the app | Mechvibes | follows the system default | maybe |
| Turn off sound for one keyboard or mouse | Mechvibes | — | maybe |

### Context

| Feature | Who has it | keymesh | Suggested |
|---|---|---|---|
| Per-app rules: own switch or mute per app | Clicking | planned (step 8) | **yes** |
| Calls: keep, soften or mute while the microphone is in use | both | — | **yes**: nobody wants clicks in a meeting |
| Quiet hours (silent between two times) | Clicking | — | **yes**: small, very calm |
| Step aside in full-screen apps | Clicking | — | maybe |
| A status line saying why there's no sound (paused, muted here, quiet hours, waiting for headphones, in a call) | Clicking | partial (permission and output notices) | **yes**, once there are rules |

### Controls and UI

| Feature | Who has it | keymesh | Suggested |
|---|---|---|---|
| Global hotkey to toggle sound | both | — | **yes** |
| Hotkeys for previous/next switch and volume (opt-in) | Clicking | — | maybe |
| Live notch that widens while typing, shows words per minute or a level meter | Clicking | notch panel planned (step 7) | decide what the notch shows; WPM may add pressure |
| Mini on-screen keyboard that lights up as you type | Clicking | — | maybe: playful, but one more thing on screen |
| Hide keymesh's menu bar icon (or the whole Mac menu bar) | Clicking | — | maybe, with the notch |
| A full app window (home, packs, ambience, settings) | Mechvibes | menu only | the owner's UI |
| Themes, a theme gallery and theme sharing | Mechvibes | — | later, with the UI |
| Start at login, start hidden, one copy at a time | Mechvibes | — | **yes**, with the `.app` (step 4) |

### Ambience

| Feature | Who has it | keymesh | Suggested |
|---|---|---|---|
| Ambience loops (Clicking: rain, ocean, fireplace, brown noise; Mechvibes: 10 incl. thunderstorm, stream, crickets, coffee shop) | both | planned (step 5) | **yes** |
| Mix several at once, each with its own volume | Mechvibes | — | maybe: one bed at a time is calmer to choose |
| Your own file on repeat (a lo-fi track, a café recording) | Mechvibes | — | **yes**: cheap, personal |
| Mute ambience apart from the keys (or together) | Mechvibes | — | **yes**, with ambience |

### Packs and community

| Feature | Who has it | keymesh | Suggested |
|---|---|---|---|
| Import a plain folder of audio files by name (`down`, `up`, `space`… in WAV/AIFF/MP3/M4A/FLAC), no manifest | Clicking | folder packs need `pack.toml` | **yes**: easiest way to share a sound |
| Import a ZIP pack, validated, hot-loaded without a restart | Mechvibes | folder + restart | **yes** |
| Online pack library: browse, filter by category/tags/license, ratings, downloads, one-click install, auto-update | Mechvibes | — | later: the collaborative idea; could start as a curated GitHub repo of packs |
| Publish a pack with a license (CC BY, MIT, CC0…) and new revisions; short links | Mechvibes | via pull request | later, with the library |
| Browser pack editor (slice a recording, auto-detect presses, even from a typing video) | Mechvibes | `keymesh-record` and `keymesh-pack slice` | no: covered natively |
| Record your keyboard and share the pack in one go | neither | record only | later: keymesh's own twist |
| Makers directory, leaderboard | Mechvibes | — | no: competition isn't calm |

### Stats

| Feature | Who has it | keymesh | Suggested |
|---|---|---|---|
| Daily key counts and best typing speed, kept locally | Clicking | — | maybe: could turn into a score to beat |

### Platform, updates, money, privacy

| Feature | Who has it | keymesh | Suggested |
|---|---|---|---|
| Windows | both | ported, untested on real PCs | **yes** (done; testing) |
| Update in the app, or a notice with a link (verified downloads) | both | — | maybe: Homebrew's `brew upgrade` may be enough |
| Headless mode for a one-off run (`--headless --soundpack …`) | Mechvibes | — | maybe |
| Debug page, export logs, per-keystroke timing trace | Mechvibes | logs; timing example | has, mostly |
| Anonymous launch ping (opt-out) | Mechvibes | — | no: nothing leaves the computer |
| Paid license ($4.99, 3 computers) | Clicking | — | no: free and MIT |
| Donations (Buy Me a Coffee, PayPal) | Mechvibes | — | maybe, later |

### Already covered

Separate press and release sounds for letters, space and big keys; per-key
character and humanised variation; harder when fast, softer when slow (and
more: pauses, repeats); stereo by key; volume apart from the system;
mouse sounds; trackpad sounds (neither app has them on Linux); own sounds
from a folder; Mechvibes pack import; up to 32 voices without clicks; steady
timing; holding a key stays quiet (auto-repeat never sounds); Linux on
Wayland and X11 with hotplug; nothing about typing kept or sent; password
fields hidden by macOS.

## Known gaps and debt

- Loading keeps at most 2 ms before a hit's peak (packs can raise it with
  `lead_in_ms`). Some approved kbsim packs have long soft attacks (Topre
  ~50 ms) that this trims; left as is on purpose, since they sound right.
- The menu's delay omits CoreAudio's stream latency, so built-in speakers
  show ~3 ms where the real figure is ~27 ms (Bluetooth is reported right).
- Embedded packs come in through `include_dir!`; after changing pack files,
  make sure the app was rebuilt (`grep` the binary for a new description).
- `~/.config/keymesh/packs-old/` holds the owner's old experimental packs;
  safe to delete once nobody misses them.

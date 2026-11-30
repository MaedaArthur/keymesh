# keymesh — next steps

Date: 2026-11-29 · Living document: update it as items land or change.
Design and history: [`design/2026-11-29-keymesh-design.md`](design/2026-11-29-keymesh-design.md).

## Where we are (v0.4)

- Menu bar app (Rust + Tauri 2), macOS. Organic key sounds: variation by key,
  pause and speed; real releases; near-simultaneous keys fuse; stereo by key
  position (2 dB at the edges).
- **23 switches in 5 categories** sorted by sound (`packs/catalog.toml`):
  Creamy, Thocky, Clacky, Clicky, Quiet. Sources: kbsim (MIT), Mechvibes'
  own Cherry MX packs (MIT, confirmed in mechvibes#120), CC0 recordings from
  Freesound. Feather is MX Red softened.
- Every key rings about as long as a letter (0.65–1.3×, enforced on load).
- Steady timing: key-to-sound spread 0.009 ms inside keymesh (was 1.45 ms).
- Mouse and trackpad clicks (off by default): Mouse Click, Trackpad Click and
  Air (the trackpad's default), picked per device in *Click sounds*.
- Tools, all Rust: `keymesh-lab` (render and analyze), `keymesh-record`
  (record your own keyboard), `keymesh-pack` (import-mechvibes, slice,
  soften, match-voice, describe, tail).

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
- **Git:** commit and push straight to `main`, no PRs, never force-push.

## Up next, in order

### 1. Confirm mouse vs trackpad detection — small, needs one log

Clicks with touch subtype 3 are taken for the trackpad; that assumption is
unverified on real hardware.

- Owner: run `RUST_LOG=keymesh_capture=debug target/release/keymesh`, click
  the trackpad (and a mouse, if any), paste the `mouse button … subtype …
  pressure … → …` lines.
- If the trackpad shows up as `Mouse`: switch detection to another signal
  (pressure, or a recent touch/gesture event before the click, which needs a
  raw `CGEventTapCreate` mask for gesture events).
- Done when a trackpad click plays Air and a mouse click plays Mouse Click.

### 2. Better sources for Mac, MacBook Pro, Typewriter, Vintage — needs downloads

These four came from Freesound's 128 kbps mp3 previews; quiet recordings
raised ~30 dB make the mp3 artifacts audible ("grainy").

- Owner: download the originals while logged in to Freesound:
  [243630](https://freesound.org/people/Silvacine/sounds/243630/) (Mac),
  [565645](https://freesound.org/people/khenshom/sounds/565645/) (MacBook Pro),
  [550340](https://freesound.org/people/Nox_Sound/sounds/550340/) (Typewriter),
  [pack 12363](https://freesound.org/people/jim-ph/packs/12363/) (Vintage 1986).
- Re-slice with the same options (in each pack's history), compare `tail`
  and `describe` numbers, replace the packs.

### 3. A real app and Homebrew — so friends can install it

Today it runs from a terminal and the keyboard permission goes to the
terminal app.

- Build a `.app` bundle with Tauri (`identifier` is already
  `dev.keymesh.app`): own icon, `LSUIElement` (menu bar only), Input
  Monitoring requested under the keymesh name.
- Start at login (a LaunchAgent or `SMAppService`), as a menu option.
- Homebrew: an own tap (`MaedaArthur/homebrew-keymesh`) with a formula that
  builds from source and installs the `.app`; a source build gets no
  Gatekeeper quarantine, so no Apple signing for v1.
- Done when a friend runs `brew install --HEAD maedaarthur/keymesh/keymesh`,
  opens keymesh from Applications, grants the permission once, and types.

### 4. Background sound (ambience)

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

### 5. Control surface for the UI and the notch

What the owner's UI (and the notch panel) will call. No screens here.

- Tauri commands: get state (switch, categories, clicks, ambience, volume,
  output device and delay), set switch, set click packs, set ambience and
  its volume, set volume, toggle sound.
- Events when state changes (from the menu, a config reload or the UI), so
  every surface stays in sync.
- Done when the menu itself is driven by the same commands and events.

### 6. The notch panel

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

### 7. Per-app rules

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
- **Windows:** capture is the only platform layer left to write.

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

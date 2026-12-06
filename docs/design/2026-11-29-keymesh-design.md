# keymesh — design

Date: 2026-11-29 · Status: agreed in conversation, pending review of this spec

## What it is

An open source (MIT) app that plays mechanical keyboard sounds while you type
in any program. What sets it apart is an **organic** sound: every stroke —
press and release — varies with the key, the pause since the previous key,
and the typing speed. The change from one stroke to the next is imperceptible
on its own, but the whole stops sounding robotic.

Audience: personal use plus friends. Distributed through Homebrew.

## Why: the computer as a calm place

Working at a computer tends to mean pressure and a head too full of things.
keymesh's bet is that the same hours can feel like a ritual instead: relaxing
and satisfying, not just productive. The keyboard sound is the first piece,
because you touch the keyboard all day. The rest of the experience goes past
typing:

- **Background sound.** Pick a soft bed to work in — rain, a café, a
  fireplace, a forest, brown noise — mixed under the keys at a low level,
  long seamless loops, crossfaded so there's never an audible seam. Sources
  must be openly licensed (CC0 or similar), same rule as the switches.
- **The notch as a control strip.** On MacBooks the black notch around the
  camera expands, on hover, into a small panel: change the music, pick the
  background sound, switch keyboard sound. Macs without a notch get the same
  panel as a pill at the top center of the screen.
- **Mouse and trackpad clicks**, with the same organic variation.

- **Made together.** The sound library is meant to grow from its users:
  anyone can record their keyboard (`keymesh-record`), build or tune a pack
  (`keymesh-pack`), and share it back through a pull request with a license
  that allows redistribution. The catalog stays curated by sound category so
  more packs never means a harder choice.

Guiding rule for every feature: it should lower the load, never add to it.
Few choices, sorted by feel (thocky, creamy…), quiet by default, nothing that
asks for attention.

Notes for later (not built):

- Notch panel: a borderless, transparent, always-on-top window sized and
  placed from `NSScreen.safeAreaInsets` / `auxiliaryTopLeftArea`, shown on
  hover. The UI itself follows the owner's own UI flow (Angular), like the
  rest of the frontend.
- Music control: macOS 15.4 closed the private MediaRemote API to third-party
  apps; "now playing" and play/pause/next need another route (AppleScript to
  Music/Spotify, or the workarounds open source notch apps use). To be
  researched before promising it.
- Ambience lives in the engine as a second, looping voice bus with its own
  volume; it doesn't go through the variation model.

## v1 scope

- **macOS first.** The code is split by layer so Windows and Linux can come
  later without a rewrite (Linux on Wayland will need `evdev`).
- **One switch**, taken from a community sound pack whose license allows
  redistribution, bundled with the app.
- **Variation forced in code** on top of that pack (approach 1: process the
  whole sample per stroke).
- **Menu bar icon** (on/off, volume, switch pack, quit) plus a **config file**
  at `~/.config/keymesh/config.toml`. No window.

Out of v1: synthesized switches, splitting samples into transient/body/release
(approach 2), settings window, spatial audio, ambience, stats, per-app rules.

## Architecture

```
keyboard ──► capture ──► variation ──► sound (SoundSource) ──► engine ──► output
             rdev        rules +       SamplePack                cpal,
                         drift         (synthesis: later)        mixer
```

Rust workspace, one crate per unit:

| Crate | Responsibility | Depends on |
|---|---|---|
| `variation` | Pure logic: key event → `Stroke`. Keeps state (last key, recent speed, drift). | nothing audio- or OS-related |
| `sound` | `SoundSource` trait: (key, `Stroke`) → voice to play. v1 impl: `SamplePack`. | `variation` (types) |
| `engine` | `cpal` output, mixer with a pool of ~32 voices, samples preloaded, callback with no allocation and no locks. Receives events through a lock-free queue. | `sound` |
| `capture` | Global key listening with `rdev`. Emits `Pressed`/`Released`. Ignores auto-repeat. Never stores text. | — |
| `app` | Binary: Tauri 2 shell running tray-only (no window), reads the config, wires everything together. | all |
| `lab` | CLI: typing sequence (synthetic or recorded, with press and release times) → WAV. The tool for tuning by ear. | `variation`, `sound` |

The boundary that matters is `variation` ↔ `sound`: the rules don't know where
the sound comes from. Replacing the pack with synthesis later is a new
`SoundSource` impl, with no change to the rules.

### Frontend

Any UI (the settings window, after v1) is built in **Angular**, served as a
Tauri 2 webview window and talking to the Rust side through Tauri commands.
v1 ships no window, but the `app` crate is a Tauri app from day one so the
Angular UI can be added without changing the shell. It lives in `ui/` when it
arrives.

## Events

```rust
enum KeyEvent {
    Pressed  { key: Key, at: Instant },
    Released { key: Key, at: Instant },
}

enum StrokeKind { Press, Release }

struct Stroke {
    kind: StrokeKind,
    intensity: f32, // 0.6..=1.4, centered on 1.0
    pitch: f32,     // pitch factor, already includes key character and jitter
}
```

OS auto-repeat (a held key) does not produce new `Pressed` events: only the
first press and the real release count.

## Variation model (initial values, all in the config)

**Press intensity** = 1.0 + the sum of the layers, clamped to 0.6..=1.4.

| Layer | Rule | Initial value |
|---|---|---|
| Key | Space | +0.15 |
| | Enter, Backspace | +0.10 |
| | Shift, Cmd, Ctrl, Option | −0.10 |
| Pause | Gap since the previous key > 600 ms | +0.05 → +0.20, growing up to 2 s |
| Burst | Gap < 120 ms | −0.05 → −0.15, by recent average speed |
| Slow drift | Mean-reverting process that evolves over **time** (not per key) | ±0.05, back to center in ~3 s |
| Tremor | Per-stroke noise | standard deviation 0.02 |

Extra rules:

- **Key character:** each key has a fixed pitch offset (±1%), derived from its
  key code — always the same for the same key.
- **No repeats:** the same key twice in a row never produces an identical
  stroke; if the difference falls below a minimum, the tremor is redrawn.

**Intensity → sound** (applied by `SamplePack`):

| Parameter | Range over intensity 0.6..1.4 |
|---|---|
| Volume | ±3 dB |
| Brightness (high shelf) | ±3 dB |
| Transient (first ~5 ms) | ±2 dB |
| Pitch | ±1.5% |
| Independent pitch jitter | ±0.5% per stroke |

Intensity is never just volume: a harder stroke is also brighter and has more
transient.

**Release:**

```
release_intensity = 0.6 × intensity of its own press
                  − up to 0.10 if the key was held > 300 ms
                  − up to 0.10 in a burst
                  + its own tremor
```

The release sound sits ~6 dB below the press. Space, Enter and Backspace get
their own release (stabilizer rattle) when the pack has that sample.

**Randomness:** seeded RNG. Fixed in tests (reproducible output), new on every
app launch.

## Sound pack

- Format: a folder with one file per key or key group (`down` and, optionally,
  `up`), plus a manifest with the mapping.
- **Missing release:** if the pack has no `up`, one is derived from `down` —
  higher pitch, quieter, shorter, less low end. Marked as provisional, to be
  replaced once synthesis exists.
- Default pack embedded in the binary. Its license is checked and recorded in
  the repo before embedding.

## Errors

| Situation | Behavior |
|---|---|
| No Input Monitoring permission | Icon shows a warning; clicking opens the right System Settings pane; resumes on its own once granted. |
| Audio output changes (headphones, Bluetooth) | Engine detects it and reopens the stream on the new output. |
| Invalid or missing pack | Falls back to the embedded pack and warns in the menu. |
| Config error | Uses the default for the invalid field, reports which line, keeps playing. |

**Privacy:** nothing typed goes to disk or network. Only the timestamps of the
latest keys stay in memory, for the rules.

## Testing

- **`variation`** (unit tests with a fixed seed, testing properties):
  - space is, on average, stronger than a letter;
  - the first stroke after a pause is stronger than one in the middle of a burst;
  - intensity always within 0.6..=1.4;
  - the same key twice in a row never yields an identical stroke;
  - drift is continuous (no jumps between close strokes);
  - a release is always weaker than its press.
- **`sound`**: in the rendered audio, high intensity has more total energy and
  more high-frequency energy than low intensity.
- **`lab`**: WAVs of the reference sequences (normal sentence, burst, pauses,
  held key) for listening tests — the final judge of "organic".
- **Latency**: measured by hand in v1; target < 10 ms from key to sound.

## Implementation notes (v0.1)

Where the first build departs from or refines the design above:

- **Capture uses a Quartz event tap directly** (`core-graphics`), not `rdev`.
  We only need key codes, and `rdev` resolves characters through the keyboard
  layout inside its callback, which we don't want on the capture thread. The
  tap also exposes the auto-repeat flag. Windows/Linux will get their own
  backend behind the same `capture::start` API.
- **`KeyEvent` timestamps are a `Duration` since an origin**, not `Instant`,
  so tests and the lab can feed synthetic timelines.
- **Device changes:** cpal 0.18 follows the default output by itself; the
  engine only rebuilds the stream on real stream errors, or when the pack
  changes.
- **Default pack:** Cream (linear) from kbsim — 5 takes for generic presses,
  dedicated space/enter/backspace presses, and real release samples for each,
  so the derived-release path isn't used by it.
- **Lab** renders every scenario twice (model on / `-flat`) and accepts
  recorded timing as CSV.
- **Not yet done:** Homebrew formula and `.app` bundle; end-to-end latency
  measurement (the stream runs with a 128-frame buffer, ~2.7 ms at 48 kHz).

## v0.2 — one keyboard, not one keyboard per key

Feedback from using v0.1, with what we measured:

| Problem heard | Cause found |
|---|---|
| Overlapping strokes sound like a separate keyboard per key; fast typing gets muddy. | Every sample carries its own case/plate resonance, each recorded separately; overlaps sum N unrelated tails. |
| Simultaneous keys all click; on a real board some merge into one fuller hit. | Every press always plays a full, independent click. |
| The sound "dies" abruptly at the end (very audible on `cream-deep`, `topre`). | kbsim recordings are truncated mid-decay: their last 3 ms are still at −22 to −42 dB below peak (a natural tail is below −60 dB). The voice stops when the file ends. |
| Fast two-finger Backspace gets disproportionately loud and smeared. | Not the model (peaks drop ~4 dB in that burst). kbsim levels are uncalibrated between keys — Cream's Backspace press is **+13 dB** over a letter, Topre's Space **+19 dB** — and Backspace has a single take, so it repeats the same loud sample. |

### Two layers: key click + shared body (decided: modal resonator)

Each stroke is split into:

- **Click** — per key: the first ~10–15 ms of the sample (windowed, with a short
  fade), still chosen per group/take and shaped by intensity as today.
- **Body** — one for the whole keyboard: a bank of 3–6 resonant modes
  (frequency, decay time, gain), like the case and plate. A stroke does not
  play a tail; it **excites the same resonator**, using its click as the
  excitation signal scaled by how much energy goes to the body.

Consequences: overlapping strokes add energy coherently to one object; tails
always decay exponentially to silence (no more cut endings); tail length is a
per-pack knob. **Energy cap:** excitation is reduced as the body's current
energy rises (soft saturation), so bursts don't build into a wall.

Body modes per pack come from analyzing the tail of its samples
(`keymesh-lab analyze <pack>` → a `[body]` section in `pack.toml`, editable by
ear). The same resonator is the foundation for synthesized switches later: a
new switch = a click character + a set of body modes.

The resonator runs inside the mixer (one per output, cheap: a few biquads per
sample). `VoiceSpec` gains a `body` share; the mixer feeds each click × share
into the resonator.

### Fusion of near-simultaneous strokes

`Stroke` gains `fusion: 0..=1`, from the gap to the previous stroke of the
same kind on *any* key:

| Gap | fusion | Effect |
|---|---|---|
| ≤ 10 ms | 1 | Click almost silent (−18 dB); the energy goes to the body. |
| 10–30 ms | 1 → 0 | Click progressively softer; the rest goes to the body. |
| > 30 ms | 0 | Normal stroke. |

Causal: the first key always plays at once (no added latency); later keys
fuse into it. Same rule for releases.

### Same key repeated fast

A new layer in `variation`: presses of the **same key** less than ~150 ms
apart are partial strokes (the finger doesn't travel the full way):
−0.05 → −0.15 intensity and a shorter click. Single-take groups get a
per-stroke micro start offset (0–1.5 ms into the click) so repeats aren't
sample-identical.

### Onset: no sound out of nowhere, every hit on time

Two more findings: the sound "appears from nothing", and on Topre "keys don't
match each other".

- kbsim files start right at the hit (Cream letters peak 2.7 ms into the
  file), and v0.1's silence trim (5 % of peak) cut whatever lead-in existed —
  an attack from zero to peak in under half a millisecond.
- Hit timing varies wildly between groups: Topre letters peak at 53 ms after
  a ~35 ms soft lead-in (the "cushioned" feel), its Space at 13 ms; Cream's
  Backspace peaks at 30 ms vs 3 ms for letters.

Fixes:

- **Gentle trim:** cut only below −50 dB, keep 2 ms of pre-roll, 1 ms fade-in.
- **Aligned hits:** each click's recorded lead-in is capped at ~6 ms, so its
  peak always lands at the same offset; the timing is then set by the model.
- **Travel layer:** the OS reports a key at actuation, mid-travel, so a real
  bottom-out comes a few ms later. A soft, short noise (keycap sliding down
  the stem) starts at the event; the click lands 2.5–6 ms later (sooner for
  harder strokes, shorter for partial ones). Configurable; 0 turns it off.

### Level calibration

On load, each group's click is normalized to the generic group's loudness.
Differences between keys come **only** from the model's rules (space +0.15,
etc.), never from how loud the source recording happened to be.

### Stereo: keys sound from where they sit

`Key` carries its position across the keyboard (`x`: −100 left edge … 100
right edge, centered where the hands meet, between G and H), from a layout
table in `capture` (`macos_key`). A key's click is quieter in the opposite ear
by up to `stereo_db` (default 2 dB at the edges, eased so the outermost keys lean less; 0 = mono). The shared body
and the travel noise stay centered — the case rings as one object.

### Level

Calibration takes out the over-loud special keys that inflated v0.1's level,
so v0.2 came out ~4.6 dB quieter. `tone.output_db` (default +4 dB) brings the
perceived level back in line; peaks stay below −3 dB.

### Body analysis, as built

Modes are searched between 150 Hz and **1.2 kHz** (below that, these short
recordings show mic rumble). A first build searched up to 7 kHz: high, long,
nearly pure modes (Cream: 3.1–5.3 kHz ringing up to 0.28 s) made every stroke
sound like **struck glass** — tail peakiness 55–69 dB vs 30–38 dB in v0.1.
Now each resonance's Q is capped at 10 (a damped case, not a bell: ~22 ms at
1 kHz), the click keeps 30 ms of the recording after the hit (its own
high-frequency texture), and the body's peak never exceeds 35 % of the
click's. Tail peakiness is 20–24 dB across seven packs. Each mode's decay is fitted on the part of the
tail before any second event (a bounce raises the level again — Cream has one
at ~36 ms), only trusted on a good fit, and capped at 2.5× the tail's overall
decay and 0.3 s. `keymesh-lab --pack <dir> --analyze` prints the result as a
`[body]` section to paste into `pack.toml` and edit by ear.

### Validation

- Lab scenarios added: `rollover` (fast typing with overlapping holds),
  `chord` (3–5 keys within 0–20 ms), `repeat` (one key, two fingers, ~95 ms).
  Before/after renders for A/B.
- Tests: fusion values by gap; repeated-key softening; calibrated groups
  within ±1 dB; body energy bounded under a 200-key burst; a single stroke's
  tail decays below −60 dB; any overlap uses exactly one body.

## v0.2.1 — shared body reverted, latency cut

**The shared body is out.** Even after the glass fix, the user heard the
packs as too different from v0.1 and too clicky ("muito estalo") — splitting
each recording into a click plus a synthetic resonance changed the character
of every switch. Each stroke plays its **whole recording** again. The body
code stays in git history (`d6e8255`) as a starting point for synthesized
switches. The travel noise layer is gone too.

Kept from v0.2, since they don't change timbre: group level calibration,
fusion and same-key repeat (now level/length only), gentle trim + 1 ms fade-in,
a 15 ms fade at the end (recordings are cut while ringing), stereo by key
position. Measured against v0.1 on isolated taps: brightness 0.178 vs 0.181
(Cream), level within 0.6 dB, tail peakiness 32–39 dB vs 30–38 dB.

**Fusion removed later.** Keeping fusion as "level only" was a mistake: its
−18 dB was meant to move a chord's second click into the shared body, and
with the body gone it only muted that click. Space pressed with a letter
(both within 10 ms) came out 19 dB under a space on its own and vanished
into the letter. Keys pressed together now each play their full stroke, as
the mixer already allowed. The old `fusion_*` settings are ignored without
a warning when an older config still has them.

**Latency.** Measured per output: Bluetooth headphones (WH-1000XM4) declare
~215 ms, built-in speakers ~27 ms — the wireless link dominates and no
software fixes it. On our side, key event → sound peak went from 8–15 ms
(v0.2) to ~2 ms plus a ~1.4 ms buffer: lead-in capped at 2 ms (Topre's
~35 ms lead-in is gone), no travel delay, 64-frame buffer. The menu shows the
output and its delay (`playback − callback` from cpal: buffer + device latency
+ safety offset; it doesn't include CoreAudio's stream latency, ~14 ms on
built-in speakers) and warns above 60 ms.

## Switch catalog (v0.3)

The user asked for a short list, not an endless one: the menu shows a
**lineup of 10** (`packs/lineup.toml`), one to four per family; the rest sits
under *More switches*. All 14 built-in packs are embedded (1.9 MB).

Targets came from a survey of the most famous switches (sales rankings,
reviewer picks, history). Sources had to license the audio for an MIT
project:

- **kbsim** (MIT): 13 switches, real press and release, 5 takes for letters.
- **Mechvibes** Cherry MX packs (MIT; the author confirmed it covers the
  recordings, mechvibes#120): **MX Red**. Each key slice holds one stroke with
  a real release ~100–150 ms in; the config's half-split doesn't follow the
  sound, so `tools/import_mechvibes.py` finds both onsets, ends presses at
  their quiet point (before the finger-lift rustle) and lets releases ring
  past the slice.
- **Freesound CC0** recordings were tried for the missing families and
  dropped: MX Silent (too quiet over the noise to tell presses from
  releases), MacBook Air (keys too quiet for the mic 32 cm away), Logitech
  K811 (typing too dense, desk thump dominates). A reconstructed silent
  switch was not attempted: the only references weren't clean enough to aim
  at, and guessing timbre is what produced the glass and the muffled thock.

**Gaps:** silent, laptop/scissor, Gateron Oil King, Boba U4T, typewriter.
Best path: record real ones with `keymesh-record`.

Packs carry a `level_db` for character on top of the shared loudness:
clicky and Model M +2–3 dB, Topre and Alpaca −2 dB.

## Every key rings about as long (v0.4)

A spacebar that is over in half the time of a letter breaks the flow of
typing (the user's words: it "pokes the brain"). Two fixes:

- **Import.** Stabilized keys (space, enter, backspace, shift) are a soft
  touch, the hit ~30 ms later, then stabilizer rattle. The letters' event
  finder took the end of the touch for the end of the press and the rattle
  for the release, so MX Red's space press was 28 ms against 56 for letters.
  `events_stabilized` takes the press peak in the first 50 ms and the release
  as the loudest event 60 ms or more after it. Letters keep the old finder;
  their files are byte-identical.
- **Load.** Each group's ring time (1 ms RMS, within 40 dB of its peak) is
  compared with the letters' of the same kind: over 1.3× is faded out at
  1.15×; under 0.65× plays the letters' sound instead. `keymesh-lab
  --analyze` prints every group's ring time and each fix. After this, no
  group of any built-in pack is outside 0.65–1.3× of its letters.

## Steady timing (v0.4)

With Bluetooth the ~200 ms can't be removed, but a delay that never changes
is one the ear adapts to in minutes; one that wanders is not. Each voice now
carries the moment its key was handled; the audio callback starts it
sample-accurately a fixed delay later (the longest buffer seen + 1 ms)
instead of at the start of the next buffer. The app logs the numbers every
~10 s of typing; `cargo run --release -p keymesh-engine --example timing`
measures it without a keyboard.

Measured on WH-1000XM4 (44.1 kHz, 64-frame buffers), 200 strokes at uneven
gaps: key to sound inside keymesh 2.451–2.460 ms (spread 0.009 ms), against
1.011–2.460 ms (spread 1.45 ms) unscheduled; 2 strokes late by 9 µs. The
device adds 204.6 ms on top, the same for every stroke. Cost: about 1 ms
more on average. Softened attacks, low-pass and reverb for Bluetooth were
considered and declined.

## Mouse and trackpad clicks (v0.4)

The tap also listens to mouse buttons (left, right, other). Each button is
a key with its own id (`0x1000 + button`), so the variation model shapes
clicks like keys: a first click after a pause lands harder, the pitch has
character per button, releases are lighter. Differences from typing: a
fast second click (a double-click) plays whole (`repeat_below_ms = 0`).
Clicks carry a source: the touch subtype (3) means trackpad, anything else
a mouse; a mouse sits a little to the right (x = 60), a trackpad centered.
The app logs each click's button and subtype at debug level, to check that
split on real hardware.

Packs live in `packs/pointer/` (outside the switch catalog): **Mouse** from
two CC0 khenshom recordings, **Trackpad** from a CC0 laptop trackpad, both
cut with `keymesh-pack slice`, 2 dB under the keys. Their samples join the
keys' in one merged bank (`SampleBank::merged`), so the engine is unchanged.
Off by default; `[pointer] enabled` or *Click sounds* in the menu.

The trackpad shouldn't sound like a mouse button: its default is **Air**,
the trackpad recording muffled to a soft pop (highs sloping to -12 dB from
800 Hz, +5 dB around 420 Hz) with a little room, made by `keymesh-pack
soften --body-db --room-ms`. The room is a diffuse tail of darkened,
decaying noise (8 ms pre-delay, -8 dB, 60 dB down in 500 ms): noise has no
notes, so it adds air without the glassy ring of the rejected body modes.
*Click sounds* in the menu picks one pack for the mouse and one for the
trackpad.

## Distribution

A Homebrew formula from the repo (own tap), building from source — a binary
built locally gets no Gatekeeper quarantine, so v1 needs no Apple signing.
Open for the plan: packaging as a `.app` bundle (needed for the Input
Monitoring permission to show up under the keymesh name) and how the formula
installs that bundle.

# keymesh — design

Date: 2026-11-29 · Status: agreed in conversation, pending review of this spec

## What it is

An open source (MIT) app that plays mechanical keyboard sounds while you type
in any program. What sets it apart is an **organic** sound: every stroke —
press and release — varies with the key, the pause since the previous key,
and the typing speed. The change from one stroke to the next is imperceptible
on its own, but the whole stops sounding robotic.

Audience: personal use plus friends. Distributed through Homebrew.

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

## Distribution

A Homebrew formula from the repo (own tap), building from source — a binary
built locally gets no Gatekeeper quarantine, so v1 needs no Apple signing.
Open for the plan: packaging as a `.app` bundle (needed for the Input
Monitoring permission to show up under the keymesh name) and how the formula
installs that bundle.

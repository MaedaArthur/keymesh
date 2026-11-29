#!/usr/bin/env python3
"""Imports a Mechvibes sound pack (one audio sprite + config.json) as a keymesh pack.

Each Mechvibes key slice is one recorded stroke: the press, then the release a
little over 100 ms later. The config's own split of the slice into two halves
does not follow the sound, so this finds both events by their onsets instead,
cuts each one, groups keys (generic letters, space, enter, backspace,
modifiers), drops takes far from the group's median level, and writes
`pack.toml` plus WAVs.

    python3 tools/import_mechvibes.py <mechvibes pack dir> <out dir> --name "MX Red"

Needs ffmpeg and numpy. Only import packs whose license covers the audio.
"""
import argparse
import json
import subprocess
import tempfile
import wave
from pathlib import Path

import numpy as np

RATE = 44_100
ENV = int(RATE * 0.001)  # 1 ms envelope windows
MAX_TAKES = {"generic": 16, "space": 3, "enter": 3, "backspace": 3, "modifier": 4}


def group_of(key: str):
    if key.startswith("Key") and len(key) == 4:
        return "generic"
    if key == "Space":
        return "space"
    if key in ("Enter", "NumpadEnter"):
        return "enter"
    if key == "Backspace":
        return "backspace"
    if key.startswith(("Shift", "Control", "Alt", "Meta")) or key == "CapsLock":
        return "modifier"
    return None


def slices(config: dict):
    """(key, start_ms, end_ms, next_start_ms) for each distinct slice, in time order."""
    if "definitions" in config:  # v2: [[start, end], [start, end]]
        raw = {k: (v["timing"][0][0], v["timing"][-1][1]) for k, v in config["definitions"].items()}
    else:  # v1: "defines": {keycode: [start, duration]} — key names unknown
        raise SystemExit("v1 configs map raw keycodes; only v2 (named keys) is supported")
    seen, spans = set(), []
    for key, span in sorted(raw.items(), key=lambda kv: kv[1]):
        if span not in seen:  # numpad aliases reuse the same slice
            seen.add(span)
            spans.append((key, *span))
    # The sprite is one continuous recording: a sound may ring past its slice,
    # up to where the next slice starts.
    nexts = [s[1] for s in spans[1:]] + [float("inf")]
    return [(k, a, b, n) for (k, a, b), n in zip(spans, nexts)]


def envelope(x):
    n = len(x) // ENV
    return np.sqrt((x[: n * ENV].reshape(n, ENV) ** 2).mean(axis=1))


def events(seg, floor):
    """Press onset, where the press has died down (its quietest point before
    anything else starts), and the release onset if any — in samples."""
    env = envelope(seg)
    top = env.max()
    loud = np.flatnonzero(env > max(floor * 10, top * 0.2))
    if len(loud) == 0:
        return None, None
    press = loud[0]
    # The release: at least 40 ms on, the level climbs back well above the
    # lowest point the press's decay reached (not just a wobble in the decay).
    lowest, quiet = np.inf, press
    for i in range(press, len(env)):
        if env[i] < lowest:
            lowest, quiet = env[i], i
        if i - press >= 40 and env[i] > max(lowest * 4, top * 0.1, floor * 8):
            return press * ENV, quiet * ENV, i * ENV
    return press * ENV, len(seg), None


def cut(x, start, end):
    seg = x[max(0, start) : max(start + 1, end)].copy()
    fade_in = min(len(seg), RATE // 1000)
    seg[:fade_in] *= np.linspace(0, 1, fade_in)
    fade_out = min(len(seg), int(RATE * 0.008))
    seg[-fade_out:] *= np.linspace(1, 0, fade_out)
    return seg


def write_wav(path: Path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "w") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes((np.clip(data, -1, 1) * 32767).astype("<i2").tobytes())


def consistent(takes, limit):
    """The `limit` takes closest to the group's median peak, within ±4 dB."""
    if not takes:
        return []
    peaks = np.array([np.abs(t).max() for t in takes])
    median = np.median(peaks)
    keep = [t for t, p in zip(takes, peaks) if abs(20 * np.log10(p / median)) <= 4]
    keep.sort(key=lambda t: abs(np.abs(t).max() - median))
    return keep[:limit]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("pack", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--name", required=True)
    args = ap.parse_args()

    config = json.loads((args.pack / "config.json").read_text())
    with tempfile.TemporaryDirectory() as tmp:
        wav = Path(tmp) / "sprite.wav"
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(args.pack / config["audio_file"]),
                        "-ac", "1", "-ar", str(RATE), "-c:a", "pcm_s16le", str(wav)], check=True)
        with wave.open(str(wav)) as w:
            x = np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(float) / 32768

    floor = np.quantile(envelope(x), 0.2)
    press, release = {}, {}
    ms = lambda v: int(RATE * v / 1000)
    for key, start_ms, end_ms, next_ms in slices(config):
        group = group_of(key)
        if group is None:
            continue
        a, b = ms(start_ms), ms(end_ms)
        limit = min(len(x), ms(next_ms) - ms(5))
        p, quiet, r = events(x[a:b], floor)
        if p is None:
            continue
        # The press ends where it has died down — before the finger lifts.
        p_end = min(a + quiet + ms(5), a + p + ms(150), limit)
        press.setdefault(group, []).append(cut(x, a + p - ms(2), p_end))
        if r is not None:
            release.setdefault(group, []).append(cut(x, a + r - ms(2), min(a + r + ms(120), limit)))

    lines = [f'name = "{args.name}"', f'description = "Imported from Mechvibes ({config.get("name", "")})."', ""]
    for kind, groups in (("press", press), ("release", release)):
        entries = []
        for group, takes in sorted(groups.items()):
            chosen = consistent(takes, MAX_TAKES[group])
            files = []
            for i, t in enumerate(chosen):
                rel = f"{kind}/{group.upper()}_R{i}.wav"
                write_wav(args.out / rel, t)
                files.append(f'"{rel}"')
            if files:
                entries.append(f"{group} = [{', '.join(files)}]")
            print(f"{kind:8} {group:10} {len(chosen):2} of {len(takes)} takes")
        if entries:
            lines += [f"[{kind}]", *entries, ""]
    (args.out / "pack.toml").write_text("\n".join(lines))


if __name__ == "__main__":
    main()

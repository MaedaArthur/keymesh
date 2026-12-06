# packs/: the sounds

Read the root [AGENTS.md](../AGENTS.md) first, especially the Sound rules
(10 to 13). Each folder here is one switch, apart from `pointer/`, which
holds the mouse and trackpad click sounds. `catalog.toml` puts every switch
in exactly one category, sorted by how it sounds.

A pack is `pack.toml`, a `press/` and a `release/` folder of WAVs, and a
`LICENSE`. `topre/pack.toml` shows the shape.

## Adding or changing a pack

Inputs
- A recording you made, or a pack whose license allows redistribution.
- For a change: the pack's current numbers from `keymesh-pack describe`,
  `keymesh-pack tail` and `keymesh-lab --pack <dir> --analyze`.

Process
- Follow [CONTRIBUTING.md](../CONTRIBUTING.md#adding-a-sound-pack). Run the
  tool as `cargo run --release -p keymesh-packtool -- <subcommand>`. Its
  subcommands are `import-mechvibes`, `slice`, `soften`, `tighten`,
  `match-voice`, `describe` and `tail`; `--help` lists the options.
- Rebuild the app after any change. The packs are embedded at build time.

Outputs
- `packs/<id>/` with `pack.toml`, the WAVs and a `LICENSE` that names the
  source and author.
- One line for the pack in one category of `catalog.toml`.

Check
- `cargo test --workspace` passes. A test fails if a pack doesn't load or
  isn't in exactly one category.
- Compare `tail` and `--analyze` with the previous version, or with a switch
  in the same category. Then listen next to a switch you know.
- Keep every key near the length of a letter. Loading enforces 0.65 to 1.3
  times, in `crates/sound/src/pack.rs`.
- Keep the menu calm: a new sound is clearly different from the others in its
  category, or better than the one it replaces.

## Don't

- Don't add audio without a license that allows redistribution, or ripped
  audio.
- Don't fix a pack with heavy low-pass, resampling or synthetic thumps
  (root rule 11).
- Don't edit a `LICENSE` file to change what it says about the source.

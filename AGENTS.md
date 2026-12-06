# keymesh: instructions for agents and contributors

keymesh is a Rust workspace whose product is a Tauri 2 menu bar app that
plays mechanical keyboard sounds as you type, on macOS, Linux and Windows.
Its bet is calm: every feature should lower the load. For what it does, how
to install it and the FAQ, read [README.md](README.md).

## Commands

```sh
cargo run --release -p keymesh                         # the app
cargo test --workspace                                 # all tests
cargo clippy --workspace --all-targets -- -D warnings  # CI runs this too
```

CI runs tests and clippy on macOS, Linux and Windows for every pull request.
Linux needs system packages first: README, "Build from source". The tools
(`keymesh-lab`, `keymesh-record`, `keymesh-pack`) are in README and in
[CONTRIBUTING.md](CONTRIBUTING.md).

## Where things are

- Crate map: README, "Layout". Don't copy it here.
- `app/src/main.rs`: tray menu and wiring. `config.rs` reads
  `~/.config/keymesh/config.toml` leniently, field by field.
  `packs.rs` embeds `packs/` and builds the switch catalog.
- `crates/capture/src/{macos,linux,windows}.rs`: one file per OS.
- `crates/sound/src/pack.rs`: loads packs and checks them.
- `packs/catalog.toml`: puts each switch in one category.

## Rules

Workflow

1. Every change goes on a branch with a pull request against `main`. Never
   commit or push to `main`, and never force-push. A ruleset rejects direct
   pushes.
2. Don't merge, tag or release unless the owner asks. Merging the release
   pull request (`chore(main): release X.Y.Z`) ships a release. release-please
   writes the version and `CHANGELOG.md`; don't edit them by hand. Anything
   outward-facing (a message to a pack's author, an issue, a post) needs the
   owner's go-ahead.
3. Write PR titles as Conventional Commits (`fix: ...`, `feat: ...`). The
   title becomes the commit on `main` and decides the next version; see
   [CONTRIBUTING.md](CONTRIBUTING.md#releasing).
4. Describe the change in the pull request. Don't commit PR descriptions or
   notes as files.

Code

5. Nothing about what you type is stored or sent. keymesh has no network
   code. Key codes may be logged only at `debug` level, never at `info` and
   never to disk. The README makes this promise to users.
6. The audio callback allocates nothing and takes no locks
   (`crates/engine/src/lib.rs`, `crates/sound/src/mixer.rs`). Key events
   reach it through a lock-free queue.
7. Capture code is per OS. You can run only your own; CI builds and tests
   all three, so keep the other two compiling.
8. The UI is the owner's own flow (Angular). Code here prepares commands,
   events and state. Don't design screens.
9. `packs/` is embedded when the app is built (`include_dir!`). After you
   change pack files, rebuild before you judge the result.

Sound

10. Calm first: few choices, quiet by default, nothing that pokes (sharp
    highs, a key that ends too soon, one ear much louder than the other).
11. Real recordings over synthesis. Gentle EQ and a light, note-free room are
    fine. Heavy low-pass, resampling, sine thumps and resonant "body" modes
    were tried and rejected: they sounded muffled ("bottom of the sea") or
    left a glassy ring. Don't propose them again without new evidence.
12. Check sound before you deliver it. Run `keymesh-pack tail` (high-frequency
    ring, peakiness) and `keymesh-lab --analyze` (levels, ring times) on the
    new version and the previous one, and check for clipping. Compare the
    numbers, then listen. Passing tests does not mean it sounds right.
13. Only audio whose license allows redistribution (MIT, CC0, CC-BY with
    credit). Every pack folder has a `LICENSE` naming the source and author.
    No ripped audio. From a reference video, measure and re-voice with
    `keymesh-pack match-voice`; never copy the audio.

Docs

14. A doc says what is true now. History belongs in git. Don't write counts
    that change; say where to find the number.
15. One home per fact. Link to it; don't copy it.
16. When you move or rename a file, search the docs for the old path.

## Where to read more

- [CONTRIBUTING.md](CONTRIBUTING.md): the pull request and release flow, the
  pack workflow and the test checklist for Linux and Windows.
- [docs/next-steps.md](docs/next-steps.md): what is planned, in order.
- [docs/design/2026-11-29-keymesh-design.md](docs/design/2026-11-29-keymesh-design.md):
  design and history in one file. Some sections describe things that were
  later removed (the shared body, fusion), so check the code before you
  trust it.
- `packs/AGENTS.md` and `app/AGENTS.md`: read when you work in those folders.

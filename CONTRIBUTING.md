# Contributing to keymesh

Thanks for helping. Bug reports, test runs on Linux and Windows, new sound
packs and code changes are all welcome.

## Build and test

You need [Rust](https://rustup.rs) (stable). On Linux, install the build
dependencies listed in the README under
[Build from source](README.md#build-from-source) first.

```sh
cargo run --release -p keymesh        # the app
cargo test --workspace                # all tests
cargo clippy --workspace --all-targets -- -D warnings
```

CI runs the tests and clippy on macOS, Linux and Windows for every pull
request, so please run both before you push.

The README's [Layout](README.md#layout) table says what each crate does.
The design and its history are in
[docs/design/2026-11-29-keymesh-design.md](docs/design/2026-11-29-keymesh-design.md),
and [docs/next-steps.md](docs/next-steps.md) lists what's planned and the
principles behind it.

## Pull requests

- Work on a branch and open a pull request against `main`. Nothing is
  pushed to `main` directly, and the maintainer merges.
- Keep each pull request to one change, with a message that says what it
  does and why.
- If it changes how keymesh sounds, say how you checked it (see below).
- Give it a [Conventional Commits](https://www.conventionalcommits.org)
  title, such as `fix: ...` or `feat: ...`. The title becomes the commit
  message on `main`, and it decides the next version (see
  [Releasing](#releasing)).

## Releasing

The titles of the pull requests merged since the last release set the next
version:

| Title | Next version |
|---|---|
| `fix: ...` | patch: 0.2.0 → 0.2.1 |
| `feat: ...` | minor: 0.2.1 → 0.3.0 |
| `feat!: ...`, or any type with `!` | major: 0.3.0 → 1.0.0 |
| `docs:`, `chore:`, `ci:`, `test:`, `refactor:` | none on their own |

After each merge, release-please updates a pull request titled
`chore(main): release X.Y.Z`. It sets that version in `app/tauri.conf.json`,
every `Cargo.toml` and `Cargo.lock`, and adds the merged changes to
[CHANGELOG.md](CHANGELOG.md). Merge it to ship.

The release workflow then tags the merge commit, builds every platform and
attaches the bundles to a draft release. Once all of them pass, it publishes
the release, and the install scripts start serving it. If a build fails, the
release stays a draft and users keep getting the previous one. Re-run the
failed jobs if the failure was a flaky runner. If it needs a code fix, delete
the draft and merge the fix, and the next release pull request ships it.

The release pull request shows no checks, and that's expected. GitHub
doesn't run workflows for pull requests that Actions opens, so the checks
the `main` ruleset requires never report on it. Merge it with the admin
bypass. It only changes version strings and the changelog, and nothing is
published until every platform has built. To
run CI on it anyway, close it and reopen it.

## Adding a sound pack

The switch library is meant to grow from what people record and build. To
add one:

1. **Record it** with `cargo run --release -p keymesh-record -- <name>`, or
   bring a pack you made: a folder with a `pack.toml` and its WAVs.
   `keymesh-pack import-mechvibes` converts a Mechvibes pack.
2. **Check that it sounds clean.** `keymesh-pack describe <pack>` reports
   brightness, weight and decay. `keymesh-pack tail` on a lab render checks
   for a glassy ring or clipping. `cargo run -p keymesh-lab -- --pack <pack>
   --analyze` checks levels. Then listen to it in the lab next to a switch
   you know.
3. **License it** so others can use it, with a `LICENSE` file in the folder
   that names the source and author. Your own recording can be MIT or CC0.
   Anything else needs a license that allows redistribution (CC0, CC-BY with
   credit, MIT). No ripped audio, and nothing without a license.
4. **Open a pull request** that adds `packs/<id>/` and puts it in one
   category of `packs/catalog.toml`, chosen by how it sounds. The tests
   check that every pack loads and sits in exactly one category.

`keymesh-pack` is `cargo run --release -p keymesh-packtool --`. Run it with
`--help` to see every subcommand.

Keep the menu calm: a new sound should be clearly different from the others
in its category, or better than the one it replaces. Use real recordings.
Gentle EQ and a light room are fine. Heavy low-pass filtering, resampling
and synthetic thumps have been tried, and they made packs sound muffled or
glassy.

## Testing on Linux and Windows

Neither has been tried on a real machine yet, so a test report is one of the
most useful things you can send. Install keymesh, start it from a terminal
with `RUST_LOG=info` set, and check:

1. Typing makes sound, with no noticeable lag on speakers or wired
   headphones.
2. Shift, Ctrl, Alt (and AltGr on Windows) and Super or the Windows key play
   a press going down and a release coming up.
3. Holding a key plays one press, not a stream of them.
4. With *Click sounds ▸ On*, mouse clicks make sound. On Linux, a touchpad
   press plays its own soft pop, and tapping the touchpad doesn't click. On
   Windows the touchpad plays the mouse sound for now.
5. On Linux, unplugging and replugging a USB keyboard keeps working within
   about 2 seconds.
6. Changing *Switch* and *Volume* takes effect at once.

The log lists the devices keymesh found (`capture:` lines) and the output
device it picked (`audio:` lines). Paste those into the issue along with
your distro or Windows version and what worked.

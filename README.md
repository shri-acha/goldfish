# Goldfish

<img src="assets/goldfish-logo.png" alt="Goldfish logo" width="180">

Goldfish helps you remove temporary compatibility code without dropping support too early. Mark the code, record which release still needs it, and let CI check when it can come out.

## Try it

With Nix flakes enabled, install Goldfish from this checkout with `nix profile install .`, or run `nix run . -- --help` to try it without installing. Try the example below in a separate Git repository.

### Mark it

Version `1.1` was the last client to send the old `name` field. In `1.2`, the server keeps a fallback for those requests. Add the comment right above the fallback. To try the Goldfish check, save this excerpt as `app.py`:

> ```python
> # goldfish:compat old-name-field
> if legacy_payload:
>     return handle_v1(req)
> ```

### Declare it

Record the same ID in `goldfish.toml`. Use a window of two minor releases:

```toml
releases = ["1.1"]

[upgrade]
window = 2
release_unit = "minor"
allow_skipped_releases = true

[compat]
require_marker = true
require_eager_migration = true

[[change]]
id = "old-name-field"
kind = "external-consumer"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Version 1.1 clients still send the old name field."
```

### Check it and retire it

```sh
goldfish check --target 1.2
```

The check passes with the marker present. Delete the marker and run it again: Goldfish reports `old-name-field: missing marker`. Restore the marker before continuing.

Keep the fallback in `1.3`. Run `goldfish release 1.2` and `goldfish release 1.3` after each respective version ships. For target `1.4`, the two-release window covers `1.2` and `1.3`, so `1.1` is out of the window:

```sh
goldfish status --target 1.4 --review-only
```

Goldfish lists `old-name-field` for review. Once a maintainer signs off, remove the fallback and its marker, and add these fields to the existing `[[change]]` entry. Replace the example URL with the actual sign-off link:

```toml
retired = "1.4"
retirement_evidence = "https://github.com/owner/repo/pull/88"
```

Check the retirement:

```sh
goldfish check --target 1.4
```

## Day-to-day workflow

Use `goldfish add` to register a change and print its marker. Omit `--window` to inherit the project default. For persisted data with eager migration enabled, configure the upgrade commands and both per-change assertions first, then pass the application’s migration ID with `--migration`.

Pass `--at PATH:LINE` to insert the marker above the fallback as part of registration. Paths are relative to the repository root and line numbers start at 1. Use `--dry-run` with `--at` to preview both edits, or `--comment-prefix` to specify `#`, `//`, or `--` when Goldfish cannot infer the comment syntax.

Run `goldfish status --target 1.4 --review-only` to see which changes need review and where they are marked. Add `--json` for CI; an empty queue is reported as `"changes": []`. Use `--verify` separately to run the project’s upgrade commands.

1. **Set up once.** Run `goldfish init` in your repository. List your published releases and set how many earlier releases you support for direct upgrades. In PR CI, run `goldfish check --target <planned-version> --base <base-commit>` once the base commit contains `goldfish.toml`. The target is the version the PR is meant to ship in.
2. **When you add compatibility code, declare it and mark it.** Add a `[[change]]` entry with the last release that used the old format or interface. Use the same ID in the code comment. If the change affects saved data, configure upgrade tests that show the old data exists before the upgrade and is migrated before the app reads it. Run `goldfish verify --target <planned-version>` to test the upgrade paths locally.
3. **After each release, update the list and review what can go.** Run `goldfish release <version>` with the shipped version, then run `goldfish status --target <version>`. A release job can run the same command after publishing and commit the updated `goldfish.toml`. The Nix package includes `goldfish issues` to preview GitHub reminders or `goldfish issues --publish` to open them from a trusted release job.
4. **Remove the compatibility code in a PR.** Remove the code and its marker, but keep the `[[change]]` entry and set `retired` to the planned version. For saved data, `check` runs the upgrade tests with the code removed; keep the existing migration. For an old client interface, record the maintainer's approval link in `retirement_evidence`. Make changes to windows or verification settings in a separate PR.

See [Architecture and setup](ARCHITECTURE.md) for release windows, upgrade tests, retirement rules, and GitHub issue setup.

## Develop Goldfish

Run `nix develop` for the pinned Rust toolchain, Git, GitHub CLI, and Python environment for Piranha. Use `nix flake check` to run the same default-feature, all-feature, and Piranha tests as CI. `nix build` builds the CLI with its runtime dependencies; on Linux, `nix build .#release` builds the standalone binary used in release archives.

`flake.lock` pins Nixpkgs, the Python wheels are pinned in `flake.nix`, and `Cargo.lock` pins Rust crates. Use `nix flake update` to refresh Nixpkgs and `nix develop -c cargo update` to update Rust crate versions.

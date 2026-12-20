# CI and release — check changes and publish tagged binaries

## Inputs

- Working: `release.yml` for GitHub Actions and `../../flake.nix` for build inputs, tests, and packaged runtime dependencies.
- Reference: `../../Cargo.toml` for the package version and features; `../../flake.lock` and `../../Cargo.lock` for pinned dependencies.

## Process

1. Trace CI through [`release.yml`](release.yml) into [`flake.nix`](../../flake.nix). The workflow defines triggers, packaging, and publication; the flake defines the builds and test matrix.
2. Inspect the tag-to-binary version check and the archive paths when changing packaging. For runtime dependencies, use the [source contract](../../src/CONTEXT.md#policy-and-command-routing) to identify the calling commands.

## Outputs

- CI check and build results; Linux release archive and checksum on qualifying tags.

## Check

From the repository root, run `nix flake check --no-update-lock-file`. For release package changes on Linux, also run `nix build .#release --no-update-lock-file`. GitHub Actions exercises tag-specific packaging and publication.

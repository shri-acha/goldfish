# Goldfish

Goldfish helps you remove temporary compatibility code without dropping support too early. Mark the code, record which release still needs it, and let CI check when it can come out.

## Try it

Build Goldfish from this checkout with `cargo install --path . --locked`. Run the example below in a Git repository.

Say version `1.1` was the last client to send `name`. In `1.2`, clients send `display_name`, but the server still accepts the old field:

> ```python
> def display_name(request):
>     if "display_name" in request:
>         return request["display_name"]
>     # goldfish:compat old-name-field
>     return request["name"]
> ```

Save that code as `app.py` and put this in `goldfish.toml`:

```toml
releases = ["1.1"]

[upgrade]
window = 1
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
reason = "Version 1.1 clients send name instead of display_name."
```

```sh
goldfish check --target 1.2
```

The check passes with the marker present. Delete the marker and run it again: Goldfish reports `old-name-field: missing marker`.

## Day-to-day workflow

```mermaid
flowchart TD
    setup["Set up Goldfish and add check to PR CI"] --> track["Add compatibility code: declare it and mark it"]
    track --> release["After publishing: add the release to goldfish.toml"]
    release --> review{"Ready for removal review?"}
    review -->|Not yet| release
    review -->|Yes| remove["Open a PR: remove the compatibility code and record retirement"]
    remove --> kind{"What did the code support?"}
    kind -->|Saved data| upgrade["CI runs upgrade tests with the code removed"]
    kind -->|Old clients| approval["Record maintainer approval in retirement_evidence"]
```

1. **Set up once.** Run `goldfish init` in your repository. List your published releases and set how many earlier releases you support for direct upgrades. In PR CI, run `goldfish check --target <planned-version> --base <base-commit>` once the base commit contains `goldfish.toml`. The target is the version the PR is meant to ship in.
2. **When you add compatibility code, declare it and mark it.** Add a `[[change]]` entry with the last release that used the old format or interface. Use the same ID in the code comment. If the change affects saved data, configure upgrade tests that show the old data exists before the upgrade and is migrated before the app reads it. Run `goldfish verify --target <planned-version>` to test the upgrade paths locally.
3. **After each release, update the list and review what can go.** Add the shipped version to `releases` and run `goldfish status --target <version>`. For GitHub reminders, build with `--features github-issues` and use `goldfish issues` to preview or `goldfish issues --publish` to open them from a trusted release job.
4. **Remove the compatibility code in a PR.** Remove the code and its marker, but keep the `[[change]]` entry and set `retired` to the planned version. For saved data, `check` runs the upgrade tests with the code removed; keep the existing migration. For an old client interface, record the maintainer's approval link in `retirement_evidence`. Make changes to windows or verification settings in a separate PR.

See [Architecture and setup](ARCHITECTURE.md) for release windows, upgrade tests, retirement rules, and GitHub issue setup.

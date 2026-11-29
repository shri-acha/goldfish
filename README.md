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

The check passes with the marker present. Delete the marker and run it again: Goldfish reports `old-name-field: missing marker`. When you retire an old client path, remove the fallback and marker, keep the entry, and record the retirement release and a link to maintainer approval.

## Where to run it

- **In PR CI:** Run `goldfish check --target <planned-version> --base <base-commit>` once the base commit contains `goldfish.toml`.
- **For saved data:** Configure upgrade tests so Goldfish can check that old data is migrated and that removing the fallback doesn't break supported upgrades.
- **After a release, optionally:** Run `goldfish issues` to preview cleanup reminders, or add `--publish` to open them on GitHub. This requires building with `--features github-issues`.

See [Architecture and setup](ARCHITECTURE.md) for release windows, upgrade tests, retirement rules, and GitHub issue setup.

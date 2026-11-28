# Goldfish

Goldfish tracks temporary compatibility code in Git repositories, regardless of
the application language or migration framework. It checks source markers,
computes supported direct upgrade paths from your release policy, and runs
your project's own upgrade procedure on representative fixtures.

## Quick start

Install with `cargo install --path . --locked`, then run `goldfish init` in the
root of a Git repository. Use `--root <path>` to run it from another directory.

```sh
goldfish status --target 1.3
goldfish check --target 1.3 --base origin/main
goldfish verify --target 1.3
```

`check` validates the current checkout. Pass the PR's base commit with `--base`
to catch deleted declarations, changes to published history, and improperly
recorded retirements. It also runs upgrade verification when the target
introduces a change requiring eager migration or retires a change. Use `verify`
on every candidate release to exercise supported paths even when the policy
didn't change. `status --verify` runs the same upgrade checks and reports their
effect on the retirement decision; plain `status` reports the policy decision.

## Declaring a change

Example `goldfish.toml` for a project about to ship 1.3:

```toml
# Append releases after publishing. Use the same list in the base and head
# of a retirement PR.
releases = ["1.1", "1.2"]

[upgrade]
window = 2
release_unit = "minor"
allow_skipped_releases = true

[compat]
require_marker = true
require_eager_migration = true

[verification]
prepare = ["python3", "scripts/verify_upgrade.py", "prepare"]
upgrade = ["python3", "scripts/verify_upgrade.py", "upgrade"]
snapshot = ["python3", "scripts/verify_upgrade.py", "snapshot"]

[verification.assertions]
workflow-step-format = ["python3", "scripts/verify_upgrade.py", "assert-workflows"]

[[change]]
id = "workflow-step-format"
kind = "persisted-data"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Saved workflows from 1.1 can contain a retired step type."
migration = "remove-retired-workflow-step"
```

Place a `// goldfish:compat workflow-step-format` comment on its own line near
each temporary compatibility path. The scanner accepts `//`, `#`, and `--`
comments in Git-tracked files and non-ignored additions. Multiple locations
can share one ID. The scanner validates explicit markers; reviewers still need
to identify new compatibility behavior and confirm the reason and last writer.

### Use with coding agents

Copy [`.agents/skills/goldfish-compat/SKILL.md`](.agents/skills/goldfish-compat/SKILL.md)
into the same path in your application repository. OpenCode discovers it there;
invoke it explicitly with `@goldfish-compat`. For team-wide guidance, add a line
to your application's `AGENTS.md` asking agents to load `goldfish-compat` before
adding or changing temporary compatibility code.

The window counts entries from the published history in the target's major
release line. `minor` uses one entry per minor release, so 1.2.1 doesn't count
as a separate upgrade source; `patch` can list it separately. Set
`allow_skipped_releases = false` to require upgrades through the immediately
preceding release. For `external-consumer` changes, interpret
`last_legacy_writer` as the last supported source release that can use the old
contract; eager data migration doesn't apply.

| Target | Supported sources | What happens to the fallback |
| --- | --- | --- |
| 1.2 | 1.1 | Introduce the fallback and eagerly migrate old data. |
| 1.3 | 1.2, 1.1 | Retain the fallback; a 1.1 installation can skip 1.2. |
| 1.4 | 1.3, 1.2 | Remove the fallback and its markers, keep the declaration with `retired = "1.4"`, and verify both paths. |

For the 1.4 check, the published history must already include 1.3. Keep applied
migrations according to the application's migration policy; Goldfish retirement
applies to the compatibility code. Consider old backups, imports, and other
producers separately if they can reintroduce the legacy format.

## Upgrade verification hooks

Goldfish executes configured commands directly, with the repository root as
their working directory. Only run verification against a trusted checkout and
configuration. Each source gets its own temporary `GOLDFISH_WORK_DIR`; the
hooks also receive `GOLDFISH_SOURCE` and `GOLDFISH_TARGET` as full versions
(for example `1.1.0`). Hooks should keep fixture state within that directory.

1. `prepare` provisions representative state for the source release.
2. `upgrade` runs the application's normal upgrade procedure against it.
3. Each applicable assertion checks its postcondition before anything opens or
   lazily migrates the records. Assertions should be read-only.
4. `snapshot` prints a deterministic representation of the upgraded state.
   Goldfish reruns the upgrade and assertions, then compares the two snapshots.

The `migration` field records the application's migration ID. The hook and
assertion supply the evidence that the upgrade did the work. A successful
verification covers the configured fixtures; it does not attest to production
installations.

Goldfish runs a change's assertion through its retirement release. Once a
later release has been published, you can remove the assertion from the
configuration and keep the historical declaration.

Run the executable lifecycle example with `cargo test --test lifecycle`.

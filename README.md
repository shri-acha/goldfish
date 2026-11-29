# Goldfish

Goldfish helps you track code that keeps older versions working. It checks
comments that mark that code, tells you which older releases you still need to
support, and runs your upgrade commands on test data.

## Quick start

Download the Linux x86-64 binary from [GitHub Releases](https://github.com/shri-acha/goldfish/releases),
or build from this checkout with `cargo install --path . --locked`. Extract the
archive and put `goldfish` on your `PATH`. Then run `goldfish init` in the root
of a Git repository. Use `--root <path>` to run it from another directory.

```sh
goldfish status --target 1.3
goldfish check --target 1.3 --base origin/main
goldfish verify --target 1.3
```

- `status` lists supported upgrade paths and tells you which fallbacks can be
  considered for removal. Add `--verify` to run the upgrade tests as well.
- `check` checks the policy and marker comments. It also tests upgrades when the
  target release removes a fallback or adds one that requires data to be migrated
  during the upgrade. Use `--base` to compare against a PR's base commit once that
  commit contains `goldfish.toml`.
- `verify` runs the upgrade tests even when no fallback was added or removed.

## Tracking a fallback

Example `goldfish.toml` for a project about to ship 1.3:

```toml
# Add releases after publishing them. Keep this list unchanged in a PR
# that removes a fallback.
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

[verification.rejection]
exit_code = 42
diagnostic = "unsupported upgrade source"
snapshot = ["python3", "scripts/verify_upgrade.py", "raw-snapshot"]

[verification.legacy_present]
workflow-step-format = ["python3", "scripts/verify_upgrade.py", "assert-legacy-workflows"]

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

Put `// goldfish:compat workflow-step-format` on its own line near each piece
of code that handles the old format. Goldfish also accepts `#` and `--` comments.
It scans tracked files and new files Git doesn't ignore. Use the same ID for
code that handles the same change. Reviewers still need to spot unmarked
fallbacks and confirm which release last used the old format.

### When can a fallback go?

The window counts earlier releases in `releases`. It starts with the same major
version and can include one bridge release: the latest shipped release of the
previous major. At 2.0, an earlier 1.x installation must upgrade to that bridge
first. If the previous major has no shipped release in the list, there is no
bridge. With `minor`, 1.2.1 doesn't count separately from 1.2. With `patch`, you
can list it separately. This also applies within 0.x; 0.x to 1.0 uses the bridge
rule. Set `allow_skipped_releases = false` to allow only the newest eligible source.

List only stable versions that shipped, in order. A tag alone doesn't count;
prereleases and never-shipped tags stay out. Keep shipped releases in the list
even if they were later withdrawn: users may still have them.

Set `window` in a `[[change]]` entry to override `[upgrade].window` for that
fallback. For example, `window = 3` looks back three earlier releases even
if the default is two. A shorter window can make the fallback eligible for
review sooner. Both windows must be positive, and if skipped releases are
disabled, only the preceding release counts.

| Target | Supported sources | What happens to the fallback |
| --- | --- | --- |
| 1.2 | 1.1 | Add the fallback and migrate old data during the upgrade. |
| 1.3 | 1.2, 1.1 | Retain the fallback; a 1.1 installation can skip 1.2. |
| 1.4 | 1.3, 1.2 | Remove the fallback and its markers, keep the declaration with `retired = "1.4"`, and verify both paths. |

For the 1.4 check, list 1.3 in `releases`. Removing the fallback doesn't mean
removing an already-applied migration. Check whether backups or imports can
still bring back data in the old format. Goldfish assumes in-place downgrades
after eager migrations are unsupported; restore a pre-upgrade backup instead.
Change windows and verification settings in a separate PR from any retirement.
Use `CODEOWNERS` and required reviews for `goldfish.toml` and the scripts it calls.

For `external-consumer` changes, `last_legacy_writer` is the last release that
can use the old interface. The window can prompt a review, but retirement needs
maintainer sign-off. Set `retirement_evidence` to an HTTPS link to that approval
and its evidence (for example, client contract results or a completed deprecation
period). Goldfish checks that the link is present; reviewers check what it says.

## How upgrade tests run

Goldfish runs the commands in `[verification]` from your repository root. Only
run commands from a checkout you trust. Each starting release gets its own
temporary directory in `GOLDFISH_WORK_DIR`. Commands also receive
`GOLDFISH_SOURCE` and `GOLDFISH_TARGET` as full versions (for example `1.1.0`).
`GOLDFISH_SOURCE_DIR` points to a disposable checkout of `v<source>` (for example
`v1.1.0`). Fetch the release tags in CI. Goldfish prints the resolved commit for
each fixture. Keep test data in `GOLDFISH_WORK_DIR`.

Goldfish tests the global upgrade window plus any extra releases covered by
windows on changes that are still active or being retired in the target
release. Each starting release is tested once. A shorter window never drops
a globally supported upgrade from verification.

1. `prepare` runs the tagged release's writer to create test data. On the newest
   supported source that can still produce the old format (or the last legacy
   writer if none are supported), `legacy_present` must find the legacy case in
   the stored data before the upgrade.
2. `upgrade` runs the application's usual upgrade command on that data.
3. The assertion checks that the expected change happened without triggering
   a migration itself. It should read the data without changing it.
4. `snapshot` prints the upgraded state in a consistent format. Sort records and
   normalize incidental values in this command. Goldfish reruns the upgrade on
   the same data and requires the assertions and snapshot to agree. This tests
   idempotency: the second upgrade must not change the logical state.

Goldfish also tests the nearest excluded shipped version, plus any excluded
legacy fixture sources. The same upgrade command must exit with the configured
code and emit the configured stderr line. The separate rejection snapshot must
capture all persisted state without normalizing away changes. It must match
before and after rejection. A generic failure does not count as rejection.

The `migration` field records the application's migration ID. The commands
and assertions check what happened to the test data. A passing test says
nothing about whether your production installations have upgraded.

Persisted-data introductions and retirements require both assertions. Once you
publish a later release, you can delete the retired entry's assertions and keep
the `[[change]]` entry as a record.

Run the example with `cargo test --test lifecycle`.

## Open GitHub issues for removal review

The release binary includes issue opening. If building from source, use
`cargo install --path . --locked --features github-issues`, then add this to
`goldfish.toml`:

```toml
[github_issues]
repository = "owner/repo"
```

```sh
goldfish issues                       # preview for the latest published release
goldfish issues --target 1.4 --publish # open missing issues using gh
```

The command only accepts releases listed in `releases` in `goldfish.toml`.
For example, it won't open an issue for 1.4 while 1.4 is still a planned
release. Once 1.4 is published and listed, Goldfish opens one review issue per
fallback that has aged out of the release window and hasn't been removed. The
issue shows short code blocks around the markers and lists the upgrades to
test. An existing issue with the same Goldfish ID, even if closed, prevents
another from being opened.

To run this automatically, use a GitHub Actions `release: { types: [published] }`
trigger. After installing Goldfish with the feature enabled, run this step in a
checkout whose `goldfish.toml` already lists the published version:

```yaml
- name: Open Goldfish removal review issues
  env:
    GH_TOKEN: ${{ github.token }}
    RELEASE_TAG: ${{ github.event.release.tag_name }}
  run: goldfish issues --target "$RELEASE_TAG" --publish
```

This assumes stable version tags like `v1.4.0`. If you update `releases` in a
separate commit after publishing, run `goldfish issues --publish` in that
checkout instead. For a same-repository destination, give the job
`contents: read` and `issues: write`. Use one Actions `concurrency` group for
issue publishing so two runs cannot both open the same issue.
Run issue publishing only from trusted release jobs. Run PR verification without
secrets or persisted Git credentials; never run fork code in a privileged job.

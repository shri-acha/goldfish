# Goldfish architecture and setup

Goldfish reads a repository's compatibility policy, checks the code marked by that policy, and runs the repository's own upgrade commands. It can also open GitHub issues when a fallback is due for review. The application still owns its migrations and decides which upgrades it accepts.

## Commands and components

For CLI command examples, see the [README quickstart](README.md#try-it). For implementation ownership and callers, see [policy and command routing](src/CONTEXT.md#policy-and-command-routing).

Commands look for `goldfish.toml` in the current repository. Use `--root <path>` to point them at another checkout. Targets can be the latest published release or a newer planned release; use the matching checkout when checking an older release. `issues` only accepts a published release listed in the policy.

## Release history and upgrade windows

- `releases` lists stable versions that shipped, in increasing order. Run `goldfish release <version>` after publishing to append the version. Rerunning it for a recorded version leaves the file unchanged. A tag alone doesn't add a version. Keep withdrawn releases in the list if they shipped. Prereleases don't count.
- `[upgrade].window` is the default number of earlier releases to consider. With `release_unit = "minor"`, list release-line versions like `1.2` instead of individual patches. With `"patch"`, each listed patch can count. The same rules apply within `0.x`.
- CLI version arguments accept stable SemVer with build metadata, such as `1.2.3+42`. Goldfish ignores the build suffix and maps the version to `1.2.0` under a minor policy or `1.2.3` under a patch policy. `goldfish.toml` still uses release-line versions for a minor policy. Verification still resolves tags by the tracked version, so keep a corresponding tag such as `v1.2.0` or `v1.2.3`.
- Goldfish takes the newest earlier releases in the target's major version first. The latest shipped release of the immediately preceding major can fill one slot. For example, `2.0` can take the latest `1.x` directly, while an older `1.x` must upgrade to that bridge first. `0.x` to `1.0` follows the same rule. With `allow_skipped_releases = false`, only the newest eligible source counts.
- A positive `window` on a `[[change]]` replaces the default **for that entry's retirement decision**. Verification always tests the global paths plus any extra paths from longer persisted-data windows for entries still active or being retired in the target. Shorter overrides never drop a global test path.

### UTC dates and time windows

Replace `[upgrade].window` with `window_days` to measure support in UTC calendar days. A change can override either default with `window` or `window_days`. Verification tests the union of the default paths and the paths covered by active persisted-data overrides. Major-version, bridge, and skipped-upgrade rules still apply. A bridge must also pass the age limit.

`goldfish release 1.2` records the current UTC date in `[release_dates]`. To supply the actual publication date or backfill an undated version, use `goldfish release 1.2 --date 2026-02-01`. The resulting entry is `"1.2.0" = "2026-02-01"`. Dates must be nondecreasing in version order; multiple releases can share a date. Backfill all published versions before enabling a time window. `check --base` protects existing publication dates.

`status`, `explain`, and `issues` without `--target` evaluate the latest published release as of today or `--as-of YYYY-MM-DD`. For an explicit target, Goldfish uses its recorded date if present. For an undated planned target, it uses UTC today or `--as-of`. `retire` records the date for an undated target when time windows are configured. Publishing records the actual date and revalidates the retirement. `--as-of` cannot change a recorded date during release checks.

`forecast --days N [--as-of YYYY-MM-DD]` shows expirations with the current release history held fixed. `forecast --next N` projects release-count windows; add `--every-days N` to also project time windows using a cadence measured from the latest publication date.

## Tracking and retiring code

Each `[[change]]` records a unique ID, a kind, a reason, the release that introduced the fallback (`introduced`), and the last release that wrote the old format or used the old interface (`last_legacy_writer`). Put `goldfish:compat <id>` on its own comment line immediately above each branch or helper that implements the fallback. Supported comment prefixes are `#`, `//`, and `--`. Goldfish scans tracked files and new files Git doesn't ignore. It can check marked code against the policy; reviewers still need to spot unmarked fallbacks.

After removing a fallback and its markers, run `goldfish retire <id> --target <version>` to update the existing declaration. Supply `--evidence <https-url>` for external-consumer sign-off if it is not already recorded. Run `goldfish check --target <version> --base <base-commit>` to check the removal and run any required verification.

- **`persisted-data`:** The window no longer requires the fallback when none of the entry's upgrade sources are at or before `last_legacy_writer`. Remove the code and markers, keep the entry, and set `retired` to the target release. `check` runs verification on that checkout. Keep existing migrations, and consider whether backups or imports can bring back old data. Goldfish assumes in-place downgrades after eager migration aren't supported; restoring a pre-upgrade backup is a separate recovery path.
- **`external-consumer`:** Retirement requires an HTTPS `retirement_evidence` link to maintainer sign-off. By default, sign-off permits retirement even if a supported source still needs the fallback. Set `require_external_consumer_window = true` in `[compat]` to require both sign-off and a clear window: no source in the entry's window may be at or before `last_legacy_writer` at the recorded retirement release. This also applies to hand-edited and previously recorded retirements. Reviewers assess the evidence; app upgrade tests are not required.

### What `--base` protects

`goldfish check --target <version> --base <base-commit>` compares the current policy with the policy in the base commit. Release history is append-only. Existing entries keep their kind and introduction release; their last legacy writer cannot move backward. Recorded retirements and their evidence stay in the policy. New entries must be introduced in the target release.

A PR that records a retirement cannot also change releases, upgrade or compatibility settings, verification settings, or existing entries' windows, migration IDs, or last legacy writers. Use required review for `goldfish.toml` and the scripts it calls: the comparison checks the configuration, not whether a script still tests what it claims.

## Persisted-data verification

For a persisted-data entry, record the app's actual `migration` ID. Introductions and retirements need two read-only checks keyed by the change ID. For example, for a change called `task-completion`:

```toml
[verification]
prepare = ["python3", "verify_upgrade.py", "prepare"]
upgrade = ["python3", "verify_upgrade.py", "upgrade"]
snapshot = ["python3", "verify_upgrade.py", "snapshot"]

[verification.legacy_present]
task-completion = ["python3", "verify_upgrade.py", "assert-missing-completed"]

[verification.assertions]
task-completion = ["python3", "verify_upgrade.py", "assert-all-completed-fields-present"]

[verification.rejection]
exit_code = 42
diagnostic = "unsupported upgrade source"
snapshot = ["python3", "verify_upgrade.py", "raw-snapshot"]
```

These commands are supplied by the project. Goldfish runs them from the repository root and passes:

| Variable | Meaning |
| --- | --- |
| `GOLDFISH_SOURCE` | Full starting version, such as `1.1.0`. |
| `GOLDFISH_TARGET` | Full version being checked. |
| `GOLDFISH_SOURCE_DIR` | Disposable checkout of `v<source>`, such as `v1.1.0`. Fetch these tags in CI. |
| `GOLDFISH_WORK_DIR` | Fresh directory for this source's fixture data. |

Goldfish prints the commit behind each source tag. `prepare` should run that checkout's writer to create test data. For each change, `legacy_present` must find the old format in the newest supported source at or before `last_legacy_writer`, or in the last legacy writer's fixture if no such source is supported.

**Supported sources:** Goldfish runs `upgrade`, checks the stored data immediately, and captures the snapshot. The assertion must inspect the stored data before an app read can convert it. Goldfish then runs the same upgrade again on the same data, repeats the assertions, and compares snapshots. This checks idempotency: a second upgrade must leave the same logical state. The snapshot command can sort records or normalize incidental values.

**Excluded sources:** Goldfish tests the newest excluded shipped release and any additional excluded sources used to show that legacy data exists. When there is an excluded source to test, `[verification.rejection]` is required. The same `upgrade` command must return the configured nonzero exit code and emit the configured line on stderr. The rejection snapshot must capture all persisted state without hiding changes; its output must match before and after the attempt.

When a verification hook fails, Goldfish prints the source commit, target, failed hook, retained fixture path, and a Bash command to run that hook alone. The command uses the original repository root and the retained source checkout and data, so you can fix a missing dependency and retry an assertion without rerunning restore or upgrade. Replay uses the data as it was left by the failed run. It runs the hook directly; Goldfish's comparisons between snapshots are performed only during full verification. Successful fixtures are cleaned up automatically; delete retained fixtures when you finish debugging.

Once a later release ships, the retired entry's assertions can be removed while the declaration stays. Test results apply to the fixtures and versions exercised; they don't demonstrate that production users have upgraded. See [`tests/lifecycle.rs`](tests/lifecycle.rs) and [`tests/fixtures/workflows.sh`](tests/fixtures/workflows.sh) for a runnable example (`nix flake check`).

### Verifying a multi-hop route

To test a specific sequence in addition to the direct paths, list its source, intermediate releases and final target in `goldfish.toml`:

```toml
[[verification.routes]]
releases = ["1.1", "1.2", "1.3"]
assertion = ["python3", "verify_upgrade.py", "assert-stored-format-for-target"]
```

Goldfish runs this route when verifying `1.3`. Every adjacent pair must be a supported direct hop under the policy, and every release before the target needs a published tag. If the route's starting release is excluded from direct upgrades to the final target, Goldfish also verifies its direct rejection on a separate fixture. Configuring a route doesn't widen upgrade windows or change retirement eligibility.

`prepare` runs once for the route, using the starting tag's writer. All hops share that `GOLDFISH_WORK_DIR`. On each hop, `GOLDFISH_SOURCE` and `GOLDFISH_TARGET` identify the two ends; `GOLDFISH_SOURCE_DIR` and `GOLDFISH_TARGET_DIR` point to their checkouts. Goldfish runs the configured `upgrade` command **from the destination checkout**: each intermediate tag must contain the release's upgrade entry point at the configured relative path. The final hop uses the current working tree, including uncommitted changes.

The route assertion and snapshot run from the current repository root. Make the assertion read the stored state and check the format expected for `GOLDFISH_TARGET`. On each hop Goldfish runs the assertion and snapshots the data, repeats the same upgrade and assertion, and compares snapshots before advancing. On the final hop it also runs the usual change assertions on both passes.

## Publishing builds

`goldfish publish <version> [--to <destination>]` runs one named `[publish.<destination>]` from the checkout. If `--to` is omitted, `publish.default` must name a configured destination. Use `--list` to see destinations and their optional descriptions. `--dry-run` prints the plan without running Git preflight, compatibility checks, or hooks, or writing the policy. Actual publishing asks for confirmation on a terminal; `--yes` explicitly authorizes it in CI.

Goldfish requires a Git checkout with a commit. By default it requires a clean working tree (including untracked, non-ignored files) and runs the same compatibility and required upgrade verification as `goldfish check`. Set `require_clean_tree = false` or `require_check = false` in `[publish]` if your workflow handles these separately. After preflight and checks it runs `build`, `deploy`, and `healthcheck` in order. Only `deploy` is required. Each stage is an array of shell commands. Every command starts in the repository root in a fresh `sh -ec` process with the inherited environment. Use a single command or a script for steps that must share shell state. Git tags, external tools, and deployment-specific behavior can be handled by project scripts.

| Environment variable | Value |
| --- | --- |
| `GOLDFISH_VERSION` | The exact supplied stable version, including any `v` prefix and build metadata |
| `GOLDFISH_TAG` | The Docker-compatible artifact tag passed via `--tag`, or the exact supplied version if omitted. Pass `--tag` when the image tag differs or the version contains `+` metadata. |
| `GOLDFISH_TARGET` | The normalized compatibility release line, e.g. `1.4.0` under a minor policy |
| `GOLDFISH_PREVIOUS_VERSION` | The latest recorded compatibility release before the target, or an empty string |
| `GOLDFISH_DESTINATION` | The selected destination name |
| `GOLDFISH_COMMIT` | The full commit ID of `HEAD` at preflight |
| `GOLDFISH_ROOT` | The absolute repository root |

Use the optional `finalize` stage for commands that commit a deployment after verification, such as a remote script that retires the previous instance. Goldfish runs these commands after `healthcheck` and before release recording. In a terminal it asks for confirmation at that point; declining leaves the deployment unfinalized. With `--yes`, Goldfish requires a configured `healthcheck` and only finalizes if it succeeds. Configure checks that exit nonzero when the deployment is unhealthy.

`record_release` defaults to `false` and can be set in `[publish]` or overridden per destination. When enabled, Goldfish uses the existing release history format to record the compatibility release after deployment, health checks, and any finalization succeed. It uses the UTC date from preflight for both time-window checks and the new history entry. An already-recorded release line is left intact. The optional `post_publish` stage runs after recording, so a notification or tagging failure is reported without undoing a successful release. Commit and distribute the updated `goldfish.toml` through your usual workflow. Set `record_release = false` for destinations such as staging that should not advance support windows.

A failed command stops the pipeline. A failed deployment or health check skips release recording, though earlier remote changes may already have taken effect. If recording fails after successful deployment, Goldfish reports that separately so you can review the policy and record the release without deploying again. Publish from a trusted checkout: the commands have the same access as the local process, including inherited CI credentials. Goldfish does not retry or roll back remote operations. If multiple CI jobs can deploy to the same destination, serialize them in CI.

With `require_clean_tree` enabled, Goldfish checks the tree again immediately before deployment and requires `HEAD` to match the preflight commit. Keep generated build outputs in ignored paths. The [Docker quickstart](README.md#publish-a-build) builds from that checkout. If you publish a prebuilt image instead, have your trusted build label it with `org.opencontainers.image.revision`, verify that label against `GOLDFISH_COMMIT`, and keep the tag immutable during transfer. The tag alone does not establish provenance.

`publish` rejects older compatibility lines, including for staging and dry runs. To restore a retained image, first verify it can read the current data and schema, then use your deployment script directly and keep the shipped release in history.

### CI persistence and recovery

`record_release` edits only the runner's local `goldfish.toml`. Before discarding the checkout, persist the change even if `post_publish` failed. For example, run this in an always-run step on a trusted runner with a Git identity and permission to push a new branch. Review and merge the resulting branch into the release branch before the next publish:

```sh
set -e
if ! git diff --quiet HEAD -- goldfish.toml; then
  git diff HEAD -- goldfish.toml
  git commit -m "Record published release" -- goldfish.toml
  git push origin "HEAD:refs/heads/release-record/$(git rev-parse HEAD)"
fi
```

If the runner has read-only credentials, upload the changed policy as a CI artifact for a maintainer to review and commit. Preserve the deployment job's failure status in either case.

If `post_publish` fails, check whether the failed command had partial effects. Run just that command and any remaining steps by hand from the repository root, restoring any required environment variables with their original values (including the deployed commit). Rerunning `publish` can fail the clean-tree check after recording, and a clean rerun deploys again.

## CI and GitHub review issues

### Automatic removal PRs

`goldfish removal-prs --target 1.4` prints a verified patch per eligible change from committed `HEAD`. When every marker for a change is [counted](README.md#remove-a-counted-fallback), Goldfish checks the stored checksums and deletes the marked lines directly. No rewrite recipe is needed. The Nix package and dev shell supply Python 3.12 and `tomlkit` for this command, and [Uber's Polyglot Piranha](https://github.com/uber/piranha) for recipe-based edits. When using the standalone release binary, make those dependencies available to `python3`.

For a change with plain markers, opt in by committing `.goldfish/piranha/<change-id>.toml`. For example, to delete a marked Python branch that returns `older()` when `legacy()` is true:

```toml
language = "python"
query = "cs if legacy():\n    return older()"
replace_node = "*"
replace = ""
```

Write one seed rewrite per change. Every marker for that ID must have one matching rewrite starting on the following line, and the rule must not match unmarked sites in those files. Use the same marker style at every site for an automated removal. Changes with plain markers and no recipe are skipped. For either removal method, Goldfish removes the markers, sets `retired`, and runs `check --base` in a disposable clone with the release tags. For external consumers, record the maintainer's HTTPS `retirement_evidence` in the declaration before running; the bot never supplies sign-off. Reviewers should inspect the patch and run the project's normal tests.

To automate publication, run this in the consuming repository's trusted release job after fetching all history and tags and checking out the current tip of its target branch:

```sh
goldfish removal-prs --target 1.4 --publish --base-branch main
```

Set the target to the planned retirement release. Configure authenticated Git pushes to `origin` and `gh` access to the same repository (`contents: write`, `pull-requests: write`, and allow Actions to create PRs when using `GITHUB_TOKEN`). Serialize publishers in one concurrency group. Each proposal opens as a draft on `goldfish/retire-<id>`; an existing PR against the same base, including a closed PR, suppresses another. A retry can reuse a pushed branch only if its tree and parent still match the verified proposal. Verification runs repository-provided commands: run this job only on trusted code.

### Issue reminders

Run `check --base` in PR CI using the planned version. Fetch the release tags for fixture generation and run project verification without secrets or persisted Git credentials.

The Nix package and release binary include issue reminders. To enable them, configure the destination:

```toml
[github_issues]
repository = "owner/repo"
```

`goldfish issues` previews candidates for the latest release listed in `releases`. Run `goldfish issues --target 1.4 --publish` to open missing issues with `gh`. It shows marked code and the checks reviewers should use. An existing issue for the same change ID, even if closed, prevents duplicates.

With time windows, a trusted scheduled job can run `goldfish issues --publish` without `--target` to find fallbacks that expire between releases. The consuming project chooses the schedule.

Run publishing from a trusted GitHub Actions job triggered after a release is published and listed in `goldfish.toml`. If the list is updated in a later commit, use that checkout instead. For same-repository publishing, give the job `contents: read` and `issues: write`, set `GH_TOKEN`, and use one concurrency group so two jobs can't open the same issue at once.

Goldfish's own branch pushes run CI. Release tags must match the Cargo package version, with an optional `v` prefix. For example, `v1.2.3` publishes a stable release, while `v1.2.3-rc.1` and `1.2.3-alpha.1` publish GitHub prereleases.

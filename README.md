# Goldfish

<img src="assets/goldfish-logo.png" alt="Goldfish logo" width="180">

Goldfish helps you remove temporary compatibility code without dropping support too early. Mark the code, record which release still needs it, and let CI check when it can come out.

[![A goldfish swimming toward the open release gate](assets/goldfish-cover.jpg)](assets/goldfish-demo.mp4?raw=true)

**[▶ Watch Goldfish in action · 53 seconds](assets/goldfish-demo.mp4?raw=true)**

## Try it

With Nix flakes enabled, install Goldfish from this checkout with `nix profile install .`, or run `nix run . -- --help` to try it without installing. Try the example below in a separate Git repository.

### Register and mark the fallback

Version `1.1` was the last client to send the old `name` field. In `1.2`, the server keeps a fallback for those requests. Save this excerpt as `app.py`:

```python
if legacy_payload:
    return handle_v1(req)
```

Initialize the policy and record the last published release. The starter policy supports a window of two minor releases:

```sh
goldfish init
goldfish release 1.1
```

You can pass the version straight from your build, for example `goldfish release 1.1.3+42`. The starter minor policy records it as `1.1.0`. A patch policy would record `1.1.3`; changing only `+42` never adds a release.

Run `goldfish add` to register the change and insert its marker above line 1 of `app.py`:

```sh
goldfish add old-name-field --kind external-consumer \
  --introduced 1.2 --last-legacy-writer 1.1 \
  --reason "Version 1.1 clients still send the old name field." \
  --at app.py:1
```

The command inserts `# goldfish:compat old-name-field` above the fallback and appends the equivalent declaration to `goldfish.toml`:

```toml
[[change]]
id = "old-name-field"
kind = "external-consumer"
introduced = "1.2.0"
last_legacy_writer = "1.1.0"
reason = "Version 1.1 clients still send the old name field."
```

Omit `--at` to print the marker for manual placement, or use `--at` with `--dry-run` to preview both edits.

### Check it and retire it

```sh
goldfish check --target 1.2
```

The check passes with the marker present. Delete the marker and run it again: Goldfish reports `old-name-field: missing marker`. Restore the marker before continuing.

Keep the fallback in `1.3`. Run `goldfish release 1.2` and `goldfish release 1.3` after each respective version ships. For target `1.4`, the two-release window covers `1.2` and `1.3`, so `1.1` is out of the window:

```sh
goldfish status --target 1.4 --review-only
```

Goldfish lists `old-name-field` for review.

`goldfish check --target 1.4` now fails until the fallback is removed and retired. It lists every due ID with the action to take:

```text
goldfish: 1 fallback due for removal review at 1.4.0:
  old-name-field: remove the fallback and run goldfish retire old-name-field --target 1.4.0
```

Being due does not waive sign-off: `old-name-field` is an external-consumer change, so add `--evidence <sign-off link>` to that `retire` command unless the sign-off link is already recorded. See the full retirement example below.

Failing is the default. Marker, base and upgrade verification checks still run first. Informational commands such as `status`, `explain`, `forecast` and `doctor` report due fallbacks without failing. `verify` is separate: it checks markers and runs upgrade verification, but neither lists due IDs nor applies `on_due`. Only `check` enforces `on_due`. To report due fallbacks as warnings and let `check` pass, add `on_due` to the existing `[compat]` table:

```toml
[compat]
require_marker = true
require_eager_migration = true
on_due = "warn"  # default: "fail"
```

In warn mode, `check` prints a warning per due ID to stderr. When `GITHUB_ACTIONS=true`, it also prints a `::warning` annotation to stdout. Any other violation still fails the check. `on_due` accepts only `"fail"` and `"warn"`.

By default, sign-off also permits early retirement. To enforce the window, set `require_external_consumer_window = true` in the existing `[compat]` table. In this example, Goldfish then rejects retirement at `1.3` even with sign-off, and still requires sign-off at `1.4`.

Once a maintainer signs off, remove the fallback and its marker, then record the retirement. Replace the example URL with the actual sign-off link:

```sh
goldfish retire old-name-field --target 1.4 \
  --evidence https://github.com/owner/repo/pull/88
```

This updates the existing `[[change]]` entry in `goldfish.toml`. Omit `--evidence` for persisted data or if the sign-off link is already recorded. Check the retirement:

```sh
goldfish check --target 1.4
```

### Preview retirement

To preview retirement before removing the fallback, run:

```sh
goldfish retire old-name-field --target 1.4 --dry-run \
  --evidence https://github.com/owner/repo/pull/88
```

The preview shows the support window, evidence or verification requirements, proposed edits and remaining marker locations. It leaves files untouched and exits unsuccessfully when blocked. Run `check` after recording the retirement to perform any required verification.

### Remove a counted fallback

For a self-contained block that can be deleted as-is, pass `--lines N` with `goldfish add --at PATH:LINE`. Count source lines from `LINE`, including any blank lines inside the block. Goldfish writes `goldfish:compat <id> lines=N sha256=<checksum>` in the comment above it.

To opt an existing marker in, or to refresh the count and checksum after reviewing a source edit, use `goldfish mark`. `--at` can point to the existing marker or the first line below it:

```sh
goldfish mark old-name-field --at app.py:1 --lines 2
```

Preview the removal when the fallback is ready to retire. For external consumers, pass your sign-off link if it isn't already recorded:

```sh
goldfish retire old-name-field --target 1.4 --remove --dry-run \
  --evidence https://example.com/approval
```

Drop `--dry-run` to delete the marker and those lines and record the retirement. Every marker for that ID must be counted. If the block or the line immediately after it has changed, Goldfish refuses the removal so you can review and refresh the marker. Plain markers still use manual retirement. Run `goldfish check --target 1.4` afterward as usual.

### Explain a single fallback

Before `1.3` ships, run `goldfish explain old-name-field --target 1.3`. It shows the recorded reason, the effective support window, and which published releases still require the fallback. In this example `1.1.0` still needs it, and Goldfish projects review at `1.4.0`. External consumers need maintainer sign-off; persisted data needs upgrade verification.

Add `--json` for structured output. `projected_review` is the target itself if the change is already due, or the first eligible release at or after the target in a simulation of up to 100 sequential releases from the latest published release, within its major version. It is `null` if no release matches or retirement is already recorded. `explain` reads only `goldfish.toml`.

### Forecast review windows

Before `1.3` ships, ask when known fallbacks first become due for removal review over the next releases:

```sh
goldfish forecast --next 3
```

```text
Forecast after 1.2.0 (minor releases, next 3)
Already due for removal review at 1.2.0: none
RELEASE  NEWLY ELIGIBLE  REMAINING REQUIRED  IDS
1.3.0    0               1                   -
1.4.0    1               0                   old-name-field
1.5.0    0               0                   -
Assumes each release ships in order under the current policy, with no new changes, retirements or policy edits.
This is a projection, not sign-off or verification: retiring a fallback still needs retirement evidence or a verified upgrade.
```

Goldfish steps forward by the configured `release_unit` within the current major version, using each change's window, the skipped-release setting and the previous-major bridge, as `status` would at that release. Each ID appears once, in the release where it first becomes eligible. `REMAINING REQUIRED` counts introduced, unretired changes that a supported source still needs. `--next` accepts 1 to 100 (default 4); `--json` emits `latest`, `release_unit`, `already_due` and a `releases` array of `target`, `newly_eligible` and `remaining_required`.

The forecast only reads `goldfish.toml`. It assumes the releases ship in order with no new changes or policy edits, and it is not sign-off or verification: retirement still needs evidence or a verified upgrade.

### Review a PR

```sh
goldfish diff --base origin/main --target 1.4
```

`diff` compares the named commit with the working tree, including new files Git doesn't ignore. It reports declaration edits, policy changes, affected upgrade sources, marker locations and verification impact. A marker that moves appears as a removal and an addition. Both revisions need a valid policy. Differences are informational; keep running `check --base` to enforce the rules.

### Check repository readiness

`goldfish doctor --target 1.4` checks policy and marker consistency. For projects with verification configured or required, it checks the verification configuration and local tags for supported sources, rejection tests and intermediate route releases. It doesn't fetch tags, run hooks or test whether commands are installed. Omit `--target` to use the latest published release. With no releases yet, specify a target for a full check. Readiness problems produce a nonzero exit status.

### Read a verification plan

`goldfish status --target 2.2 --json` keeps the default direct upgrade releases in `sources`. The additional `verification.sources` array lists each supported fixture source and its `reasons`, newest first. For example, a default window of two might include `2.1` and `2.0`. A persisted-data change with a window of three can also include the last `1.x` release: its reasons identify the change and the previous-major bridge. The bridge occupies a window slot. Unsupported fixtures used to test rejection are outside this list.

`verification.state` is `planned` unless you add `--verify`. With `--verify --json`, verification progress goes to stderr; a successful run emits an `executed` report on stdout. `--review-only` filters the change list but preserves the verification plan.

### Use a time window

Replace `window = 2` in `[upgrade]` with `window_days = 90` to support releases for 90 calendar days. To override just one change, pass `--window-days 90` to `goldfish add`.

`goldfish release <version>` records today's UTC date. Pass `--date YYYY-MM-DD` for a release published on another day. Backfill undated versions with the same command before enabling time windows.

```sh
goldfish status --review-only
goldfish forecast --days 90
goldfish check --target 1.4 --as-of 2026-05-10
```

A source is still supported on day 90 and expires on day 91. For time-based policies, `goldfish issues --publish` checks today's review queue when called without a target. Run it on whatever schedule your project chooses.

See [Architecture and setup](ARCHITECTURE.md) for release windows, upgrade tests, retirement rules, and GitHub issue setup.

## Publish a build

Define a destination in `goldfish.toml` to run a project's own build and deploy commands. For example, with `production` configured as an SSH host alias:

```toml
[publish]
default = "production"

[publish.production]
description = "Private VPS"
build = ["cargo build --release"]
deploy = ['rsync -a target/release/myapp production:/opt/myapp/myapp', 'ssh production sudo systemctl restart myapp']
healthcheck = ['ssh production systemctl is-active --quiet myapp']
record_release = true
```

```sh
goldfish publish --list
goldfish publish 1.4.3+42 --to production --dry-run
goldfish publish 1.4.3+42 --to production
```

Use `--yes` in CI. The runner needs access to the destination and the tools named in your commands; use existing SSH configuration, agents, or CI secrets for credentials. See [Publishing builds](ARCHITECTURE.md#publishing-builds) for stage order, version variables, and failure behavior.

### Ship an existing Docker image over SSH

Omit `build` when the image already exists locally. Goldfish checks the checkout; `--tag` alone says nothing about which commit produced the image. Have your trusted build set `--label "org.opencontainers.image.revision=$(git rev-parse HEAD)"` and keep tags immutable during transfer. The example checks that label before upload. It assumes `production` is an SSH alias, `/opt/myapp` exists on the VPS, and `./deploy` is your own deployment script:

```toml
[publish.vps]
deploy = ['''
  revision=$(docker image inspect --format '{{ index .Config.Labels "org.opencontainers.image.revision" }}' "myapp:$GOLDFISH_TAG")
  if [ "$revision" != "$GOLDFISH_COMMIT" ]; then
    echo "Image revision does not match $GOLDFISH_COMMIT" >&2
    exit 1
  fi
  bash -o pipefail -c 'docker save "myapp:$GOLDFISH_TAG" | gzip | ssh production "cd /opt/myapp && docker load"'
  ssh production "cd /opt/myapp && ./deploy up '$GOLDFISH_TAG'"
''']
healthcheck = ['ssh production "cd /opt/myapp && ./deploy status && curl -fsS http://localhost:8080/health"']
finalize = ['ssh production "cd /opt/myapp && ./deploy finish"']
record_release = true
```

```sh
goldfish publish 1.4.3 --to vps --tag 2026.12.31-1
```

The compressed image streams directly to `docker load`, which preserves its local name and tag. There is no registry or archive to clean up. Review the status and health check before confirming finalization. Declining leaves the deployment unfinalized and the release history untouched.

**Rollback:** `publish` rejects older compatibility lines even for staging and `--dry-run`. To restore a known-good image retained on the VPS, first verify it can read the current data and schema. Then use your deployment script directly, without checking out old policy files:

```sh
ssh production 'cd /opt/myapp && ./deploy up 2026.12.30-1 && ./deploy status && curl -fsS http://localhost:8080/health'
# Only after verifying the restored version:
ssh production 'cd /opt/myapp && ./deploy finish'
```

Keep the shipped release in history. See [CI persistence and recovery](ARCHITECTURE.md#ci-persistence-and-recovery) for saving the record and retrying a failed notification.

## Develop Goldfish

Run `nix develop` for the pinned Rust toolchain, Git, GitHub CLI, and Python environment for Piranha. Use `nix flake check` to run the same default-feature, all-feature, and Piranha tests as CI. `nix build` builds the CLI with its runtime dependencies; on Linux, `nix build .#release` builds the standalone binary used in release archives.

`flake.lock` pins Nixpkgs, the Python wheels are pinned in `flake.nix`, and `Cargo.lock` pins Rust crates. Use `nix flake update` to refresh Nixpkgs and `nix develop -c cargo update` to update Rust crate versions.

## License

Goldfish is licensed under the [MIT License](LICENSE).

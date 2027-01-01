# Goldfish

<img src="assets/goldfish-logo.png" alt="Goldfish logo" width="180">

Goldfish helps you remove temporary compatibility code without dropping support too early. Mark the fallback, record which release still needs it, and let CI tell you when it can come out.

[![Watch the 53-second Goldfish demo](assets/goldfish-cover.jpg)](assets/goldfish-demo.mp4?raw=true)

## Try it

From this checkout, run `nix profile install .` with Nix flakes enabled. Use a separate Git repository for the example.

### Register and mark the fallback

Version `1.1` was the last client to send the old `name` field. In `1.2`, the server keeps this fallback at the start of `app.py`:

```python
if legacy_payload:
    return handle_v1(req)
```

```sh
goldfish init
goldfish release 1.1
goldfish add old-name-field --kind external-consumer \
  --introduced 1.2 --last-legacy-writer 1.1 \
  --reason "Version 1.1 clients still send the old name field." \
  --at app.py:1
goldfish check --target 1.2
```

`add` records the change in `goldfish.toml` and inserts `# goldfish:compat old-name-field` above the fallback. `check` requires the marker while the fallback is still supported.

### Check it and retire it

Record `1.2` and `1.3` as they ship. For target `1.4`, the default two-release window covers `1.2` and `1.3`, so `1.1` is out of the window:

```sh
goldfish release 1.2
goldfish release 1.3
goldfish status --target 1.4 --review-only
```

`check --target 1.4` now fails until the due fallback is retired. After a maintainer signs off, delete the fallback and its marker, then record the retirement with the actual sign-off URL:

```sh
goldfish retire old-name-field --target 1.4 \
  --evidence https://github.com/owner/repo/pull/88
goldfish check --target 1.4
```

### Remove a counted fallback

For a block that can be deleted as-is, add `--lines N` to `goldfish add --at PATH:LINE`, or update an existing marker with `goldfish mark old-name-field --at app.py:1 --lines 2`. The count includes blank lines in the fallback. While the block is still in place, preview with `goldfish retire ... --remove --dry-run` using the same target and evidence as above. Drop `--dry-run` to delete the block and record retirement together. Goldfish refuses to delete a block whose checksum no longer matches.

See [Architecture and setup](ARCHITECTURE.md) for release policies, upgrade tests, and CI integration. Run `goldfish --help` for the full command list.

## Publish a build

Goldfish can run your project's build, deploy, and health-check commands and record the release after they succeed. This example builds a Docker image from the checkout and streams it to a VPS. It assumes a `Dockerfile` in the repo, Docker on both hosts, a `production` SSH alias, and a VPS script at `/opt/myapp/deploy` that starts `myapp:<tag>` and exposes `/health` on port 8080.

```toml
[publish.vps]
build = ['docker build -t "myapp:$GOLDFISH_TAG" .']
deploy = ['bash scripts/deploy-vps.sh']
healthcheck = ['ssh production curl -fsS http://localhost:8080/health']
record_release = true
```

`scripts/deploy-vps.sh`:

```bash
#!/usr/bin/env bash
set -euo pipefail

docker save "myapp:$GOLDFISH_TAG" | ssh production docker load
ssh production "/opt/myapp/deploy '$GOLDFISH_TAG'"
```

```sh
goldfish publish 1.4.3 --to vps --dry-run
goldfish publish 1.4.3 --to vps
```

Commit the config and script before publishing: Goldfish expects a clean checkout by default. See [Publishing builds](ARCHITECTURE.md#publishing-builds) for tags, CI, and recovery.

## Develop Goldfish

Run `nix develop` for the pinned toolchain, `nix flake check` for the CI test suites, or `nix build` to build the CLI. On Linux, `nix build .#release` builds the standalone release binary.

## License

[MIT](LICENSE)

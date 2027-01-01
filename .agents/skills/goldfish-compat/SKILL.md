---
name: goldfish-compat
description: Use when adding, changing, reviewing, or retiring a temporary fallback, adapter, or migration for an older client, release, API, or saved format. Register and mark compatibility code, check release windows, and verify retirement with Goldfish.
---

# Add a compatibility fallback

1. **Identify what needs it.** Read the proposed branch and its callers, then consult the relevant `README.md`, `AGENTS.md`, domain guides such as `AGENTS_KNOWLEDGE.md`, linked issue, and tests or historical producers. Name the supported older consumer or stored format, explain what would break without the fallback, and cite the evidence in the change summary. A generic retry, error fallback, or `TODO` is not evidence of a legacy contract. If the compatibility promise or last affected release is unclear, surface the question before introducing a speculative fallback.
2. **Keep the fallback narrow.** Select it only for the confirmed older input or consumer. Keep the current path and current writers on the new contract. Verify both cases using the repository's usual tests: an older example still works, and current inputs still take the current path.
3. **Confirm the release policy.** Read the target repository's `goldfish.toml` and reuse any existing `[[change]]` for the same obligation. If policy is absent, ask for the release policy and history before bootstrapping it with `goldfish init`. Confirm the planned introduction release and the last published release that wrote the old format or used the old contract. Inherit `[upgrade].window` by default. Use a per-change override only when there is a specific support obligation that justifies it; it sets this change's review window independently of other changes.
4. **Register and mark it.** For a new obligation, choose a unique lowercase hyphenated ID and kind (`persisted-data` or `external-consumer`). For persisted data, prepare real migration verification before registering; see below. Run `goldfish add` from the target repository root, then place the printed marker above each fallback. Leave `retired` unset.
5. **Run Goldfish.** From the target repository root, run `goldfish check --target <release>`. In a PR, add `--base <base-commit>` if that commit already contains `goldfish.toml`. For persisted-data changes, also run `goldfish verify --target <release>` against the configured fixtures so skipped-release paths and retries are checked. Report the results and any checks you couldn't run.

```sh
goldfish add old-client-field --kind external-consumer --introduced 1.2 \
  --last-legacy-writer 1.1 --reason 'Version 1.1 clients send the old field'
```

Pass `--window <releases>` or `--window-days <days>` when the change needs an override. Time windows require publication dates for all tracked releases. For persisted data, use `--kind persisted-data --migration <migration-id>`.

## Verify persisted-data migrations

Use the application's normal upgrade procedure and its real migration ID. Configure `[verification]` with `prepare`, `upgrade`, and `snapshot` commands. Have `prepare` run the tagged release's writer from `GOLDFISH_SOURCE_DIR`. Before registering, add two read-only commands keyed by the change ID: `[verification.legacy_present]` proves the old format exists before upgrade, and `[verification.assertions]` proves it is gone immediately after upgrade, before an app read can convert it. Configure `[verification.rejection]` when there are unsupported direct upgrade sources to test.

## Exact marker syntax

Use a standalone comment immediately above each temporary branch or helper carrying the obligation. Use the same ID across related paths; do not mark ordinary current behavior or the historical migration itself. Keep trailing explanations in the declaration or in a separate comment.

For example, put `# goldfish:compat workflow-step-format` immediately above the Python branch that handles a retired workflow step. Languages with `//` comments use `// goldfish:compat workflow-step-format`; SQL-style comments use `-- goldfish:compat workflow-step-format`. If the source language has no supported comment form, flag that limitation instead of inserting invalid syntax.

For a self-contained fallback that can be deleted as-is, add `--at PATH:LINE --lines N` when registering. Use `goldfish mark <id> --at PATH:LINE --lines N` to opt in an existing block or refresh its checksum after reviewing a change. If every marker for the change is counted, use `goldfish retire <id> --target <release> --remove --dry-run` to preview the exact deletions and then omit `--dry-run` to apply them. Obtain sign-off and run post-retirement checks as for manual removal.

## Review and retire fallbacks

After a release ships, add it to `releases` and run `goldfish status --target <release> --review-only`. Add `--json` for CI, or omit `--review-only` to see which releases still require each fallback. With a two-release minor window, a fallback that last supported `1.1` enters review at `1.4`; with a three-release override it enters at `1.5`, assuming consecutive releases and skipped upgrades are allowed. Each change enters review independently.

Use GitHub issues to coordinate removal. Goldfish can open reminders when changes enter the queue, and CI checks the retirement itself. When retiring a fallback, remove its code and markers, then run `goldfish retire <id> --target <release>` to set `retired` on the existing declaration. For external consumers, pass `--evidence <https-url>` for maintainer sign-off if `retirement_evidence` is not already recorded. Keep existing migrations and run `goldfish check --target <release> --base <base-commit>` on the removal checkout to verify persisted-data upgrades. Make window and verification-setting changes separately from retirement.

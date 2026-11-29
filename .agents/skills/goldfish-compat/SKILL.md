---
name: goldfish-compat
description: Use when adding or changing a temporary fallback, adapter, or migration for an older client, release, API, or saved format. Determine whether compatibility is needed, then declare and mark it for Goldfish.
---

# Add a compatibility fallback

1. **Identify what needs it.** Read the proposed branch and its callers, then consult the relevant `README.md`, `AGENTS.md`, domain guides such as `AGENTS_KNOWLEDGE.md`, linked issue, and tests or historical producers. Name the supported older consumer or stored format, explain what would break without the fallback, and cite the evidence in the change summary. A generic retry, error fallback, or `TODO` is not evidence of a legacy contract. If the compatibility promise or last affected release is unclear, surface the question before introducing a speculative fallback.
2. **Keep the fallback narrow.** Select it only for the confirmed older input or consumer. Keep the current path and current writers on the new contract. Verify both cases using the repository's usual tests: an older example still works, and current inputs still take the current path.
3. **Declare and mark it.** Read the target repository's `goldfish.toml` and reuse any existing `[[change]]` for the same obligation. Otherwise add one unique lowercase hyphenated `id`, choose `kind = "persisted-data"` or `"external-consumer"`, and set `introduced`, `last_legacy_writer`, and a specific `reason`. `introduced` is the target release adding the fallback; `last_legacy_writer` is the last published release that can write the older format or use the older contract. Confirm both against the project's release history. If policy is absent, ask for the release policy and history before bootstrapping it with `goldfish init`. Goldfish reads TOML.
4. **Prove the migration is eager.** For persisted data, use the project's normal upgrade procedure and record the real migration ID in `migration`. Configure `prepare` to run the tagged release's writer from `GOLDFISH_SOURCE_DIR`. Add a read-only `[verification.legacy_present]` command keyed by the change ID to prove the old format exists before upgrade, and a read-only `[verification.assertions]` command to prove it is gone immediately after upgrade, before an app read can convert it. Configure `[verification.rejection]` for unsupported direct upgrades. External consumers need maintainer sign-off and a `retirement_evidence` link at retirement instead of migration tests.
5. **Run Goldfish.** From the target repository root, run `goldfish check --target <release>`. In a PR, add `--base <base-commit>` if that commit already contains `goldfish.toml`. For persisted-data changes, also run `goldfish verify --target <release>` against the configured fixtures so skipped-release paths and retries are checked. Report the results and any checks you couldn't run.

## Exact marker syntax

Use a standalone comment immediately above each temporary branch or helper carrying the obligation. Use the same ID across related paths; do not mark ordinary current behavior or the historical migration itself. Keep trailing explanations in the declaration or in a separate comment.

For example, put `# goldfish:compat workflow-step-format` immediately above the Python branch that handles a retired workflow step. Languages with `//` comments use `// goldfish:compat workflow-step-format`; SQL-style comments use `-- goldfish:compat workflow-step-format`. If the source language has no supported comment form, flag that limitation instead of inserting invalid syntax.

Leave `retired` unset when adding the fallback. When the release window eventually allows removal, verify the supported upgrades with the fallback removed before treating the retirement as complete.

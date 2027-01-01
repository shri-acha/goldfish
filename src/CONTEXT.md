# Source — implement the Goldfish CLI and policy library

## Inputs

- Working: the command or module named in the routing table below and its regression cases in `../tests/lifecycle.rs`.
- Reference: `../Cargo.toml` for targets and features and `../ARCHITECTURE.md` for the consumer-facing contract. Start with the relevant section rather than loading the full guide and all modules.

## Process

1. Use the table to find where the behavior is owned. Trace the relevant command in [`main.rs`](main.rs) to its implementation.
2. Update the owning module and inspect the named callers when a shared policy rule, Git operation, or verification contract changes.

### Policy and command routing

| Change | Owning files and callers |
| --- | --- |
| Parse, validate, and evaluate policy | [`lib.rs`](lib.rs) exports [`policy.rs`](policy.rs) as `goldfish::policy`. The [CLI](main.rs), verification planner, and command modules use that public library API. |
| Write a policy or place markers | [`main.rs`](main.rs) owns `init`; [`add.rs`](add.rs), [`release.rs`](release.rs), and [`retire.rs`](retire.rs) handle their respective writes. [`marker.rs`](marker.rs) handles marker placement for `add`. [`repository.rs`](repository.rs) loads and edits policy, scans markers, and compares a base commit. |
| Build and publish to a configured destination | [`publish.rs`](publish.rs) owns preflight and command execution, reuses the CLI compatibility check and [`release.rs`](release.rs) for optional history recording. See [Publishing builds](../ARCHITECTURE.md#publishing-builds). |
| Report policy and working-tree impact | [`main.rs`](main.rs) owns `status`; [`diff.rs`](diff.rs), [`doctor.rs`](doctor.rs), [`explain.rs`](explain.rs), and [`forecast.rs`](forecast.rs) own the other reports. Diff uses the repository scan and verification plan; doctor uses the plan to check readiness; explain shares projection logic with forecast. |
| Plan or execute upgrade verification | [`verify.rs`](verify.rs) is shared by the CLI's `check`, `verify`, and `status` paths and the reporting callers above. Hook inputs and fixture behavior are described in [persisted-data verification](../ARCHITECTURE.md#persisted-data-verification). |
| Publish GitHub reminders or proposals | [`github_issues.rs`](github_issues.rs) is gated by the `github-issues` feature. [`main.rs`](main.rs) embeds [`removal_prs.py`](removal_prs.py) and invokes it with `python3` for `removal-prs`. See [CI and release](../.github/workflows/CONTEXT.md) for packaged runtime dependencies. |

## Outputs

- The `goldfish` binary and the `goldfish::policy` library. Individual commands emit reports or update files in the consuming repository.

## Check

Run the applicable checks in the [test contract](../tests/CONTEXT.md) from the repository root.

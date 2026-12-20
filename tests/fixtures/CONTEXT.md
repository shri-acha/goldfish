# Fixtures — model a consuming repository's persisted-data hooks

## Inputs

- Working: `workflows.sh` and the scenario that embeds it in `../lifecycle.rs`.
- Reference: `../../ARCHITECTURE.md` for [the hook contract](../../ARCHITECTURE.md#persisted-data-verification).

## Process

1. Find the embedding test in [`../lifecycle.rs`](../lifecycle.rs). It owns the tagged writers, policy, and switches for the scenario.
2. Trace the requested hook in [`workflows.sh`](workflows.sh): prepare data using the tagged writer, upgrade it, inspect it for legacy or current data, or snapshot it. Keep test-only failure switches tied to the scenarios that use them.

## Outputs

- Data under the test run's `GOLDFISH_WORK_DIR`, with stdout, stderr, and exit status consumed by verification. No fixture output is checked in.

## Check

Run the affected embedding scenarios using the targeted command in [the test contract](../CONTEXT.md#check).

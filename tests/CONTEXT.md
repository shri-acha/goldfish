# Tests — check Goldfish through its public commands

## Inputs

- Working: `lifecycle.rs` for CLI and policy scenarios, `removal_prs.sh` for the Piranha workflow, and `fixtures/workflows.sh` when a scenario needs stored upgrade data.
- Reference: `../src/CONTEXT.md` for implementation owners and `../flake.nix` for the default-feature and all-feature checks and shell test wiring.

## Process

1. Follow the relevant scenario in [`lifecycle.rs`](lifecycle.rs) or [`removal_prs.sh`](removal_prs.sh). Both exercise the built CLI in disposable Git repositories.
2. For upgrade scenarios, use the [fixture contract](fixtures/CONTEXT.md) to trace tagged writers, hook behavior, and stored data.

## Outputs

- Test results in Cargo and Nix. The fixture repositories and generated data are temporary.

## Check

From the repository root, run `nix flake check` for the same coverage as CI. To iterate on one Rust scenario, run `nix develop -c cargo test --locked --all-features --test lifecycle TEST_NAME` with the scenario's test name. The Cargo command does not run the Piranha shell test.

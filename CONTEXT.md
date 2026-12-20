# Goldfish — change-impact map

Use the row closest to the behavior you are changing. Open its starting point and the relevant check; follow the linked consumers if the change crosses that boundary.

| If you change… | Start at | Check the impact on… |
| --- | --- | --- |
| Policy schema, release history, windows, or retirement eligibility | [`src/policy.rs`](src/policy.rs) | [CLI consumers and policy writers](src/CONTEXT.md#policy-and-command-routing), [lifecycle tests](tests/CONTEXT.md), [policy setup guide](ARCHITECTURE.md#release-history-and-upgrade-windows) |
| Marker placement, scanning, or base comparison | [`src/marker.rs`](src/marker.rs), [`src/repository.rs`](src/repository.rs) | [Registration, retirement, and reporting commands](src/CONTEXT.md#policy-and-command-routing), [lifecycle tests](tests/CONTEXT.md) |
| Upgrade sources, test hooks, retries, rejection, or multi-hop routes | [`src/verify.rs`](src/verify.rs) | [CLI verification callers](src/CONTEXT.md#policy-and-command-routing), [fixture contract](tests/fixtures/CONTEXT.md), [hook setup guide](ARCHITECTURE.md#persisted-data-verification) |
| GitHub issue reminders or draft removal PRs | [`src/github_issues.rs`](src/github_issues.rs), [`src/removal_prs.py`](src/removal_prs.py) | [Feature and runtime wiring](src/CONTEXT.md#policy-and-command-routing), [integration checks](tests/CONTEXT.md), [consumer setup](ARCHITECTURE.md#ci-and-github-review-issues) |
| Build inputs, packaging, or tagged release publication | [`Cargo.toml`](Cargo.toml), [`flake.nix`](flake.nix), [release workflow](.github/workflows/release.yml) | [CI and release contract](.github/workflows/CONTEXT.md), [developer commands](README.md#develop-goldfish) |
| Installation, usage, or the README demo | [README](README.md), [media assets](assets/), [architecture and setup](ARCHITECTURE.md) | [Consumer skill](.agents/skills/goldfish-compat/SKILL.md), command syntax in [`src/main.rs`](src/main.rs) |

## Layout and status

This is a compact System map over the existing Cargo, Nix, and GitHub layout. It uses a single impact table in place of separate object and process shelves. The table routes to the source of truth; edit that source if behavior changes. The README and setup guide are stable references; built binaries, CI archives, and temporary fixture repositories are generated outputs. No stage numbering or `check.md` files: tasks start in the affected component, and checks report through their exit status and CI jobs.

Paths already consumed across boundaries include source and test paths used by Cargo and Nix, workflow discovery under `.github/workflows/`, and README asset paths. A sibling downstream checkout also links to the README quickstart and to the persisted-data guide at a pinned revision. Check with the owner before moving a path others might use.

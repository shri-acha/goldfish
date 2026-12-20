# Goldfish — repository guide

Goldfish is a Rust CLI for tracking and retiring temporary compatibility code.

| To work on… | Start here |
| --- | --- |
| A code change and its downstream effects | [Change-impact map](CONTEXT.md) |
| CLI commands, release policy, markers, or verification | [Source contract](src/CONTEXT.md) |
| Regression tests or tagged upgrade fixtures | [Test contract](tests/CONTEXT.md) |
| Nix packaging or GitHub releases | [CI and release contract](.github/workflows/CONTEXT.md) |
| Using Goldfish in another repository | [Quickstart](README.md) and [architecture and setup](ARCHITECTURE.md) |
| Registering or retiring a fallback in a consuming repository | [Goldfish compatibility skill](.agents/skills/goldfish-compat/SKILL.md) |

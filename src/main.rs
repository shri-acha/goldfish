mod add;
mod diff;
mod doctor;
mod explain;
mod forecast;
#[cfg(feature = "github-issues")]
mod github_issues;
mod marker;
mod release;
mod repository;
mod retire;
mod verify;

use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use goldfish::policy::{ChangeKind, Release};

const STARTER: &str = r#"# Published releases, in order. Run goldfish release <version> after publication.
releases = []

[upgrade]
window = 2
release_unit = "minor"
allow_skipped_releases = true

[compat]
require_marker = true
require_eager_migration = true
"#;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Git repository root containing goldfish.toml
    #[arg(long, global = true, default_value = ".")]
    root: PathBuf,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Preview verified Piranha removal patches, or open draft PRs on origin
    RemovalPrs {
        #[arg(long)]
        target: Release,
        /// Publish from the current checkout of this origin branch
        #[arg(long, requires = "publish")]
        base_branch: Option<String>,
        #[arg(long, requires = "base_branch")]
        publish: bool,
    },
    /// Create a starter goldfish.toml
    Init,
    /// Register a compatibility change and print its source marker
    Add(add::Add),
    /// Record the retirement of a compatibility change after removing its fallback
    Retire(retire::Retire),
    /// Compare a commit's compatibility policy and markers with the working tree
    Diff {
        #[arg(long)]
        base: String,
        #[arg(long)]
        target: Release,
    },
    /// Diagnose repository readiness without running verification hooks
    Doctor {
        /// Defaults to the latest published release
        #[arg(long)]
        target: Option<Release>,
    },
    /// Append a published release to goldfish.toml
    Release {
        /// Published stable version (for example, 1.2 or v1.2.3+42)
        version: Release,
    },
    /// Check source markers and verify introductions and retirements due in this release
    Check {
        #[arg(long)]
        target: Release,
        /// Commit whose policy is the baseline for PR checks
        #[arg(long)]
        base: Option<String>,
    },
    /// Run trusted project upgrade commands against supported source releases
    Verify {
        #[arg(long)]
        target: Release,
    },
    /// Report which changes are still required or can be reviewed for retirement
    Status {
        #[arg(long)]
        target: Release,
        /// Run trusted project upgrade commands with the current checkout
        #[arg(long)]
        verify: bool,
        /// Only include unretired changes due for removal review
        #[arg(long)]
        review_only: bool,
        /// Emit a machine-readable release report
        #[arg(long)]
        json: bool,
    },
    /// Explain why a compatibility change is still needed or can be reviewed
    Explain {
        /// ID of the registered compatibility change
        id: String,
        #[arg(long)]
        target: Release,
        /// Emit a machine-readable explanation
        #[arg(long)]
        json: bool,
    },
    /// Project when fallbacks first become due for removal review in upcoming releases
    Forecast {
        /// Number of upcoming releases to project (1-100)
        #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u8).range(1..=i64::from(forecast::MAX_RELEASES)))]
        next: u8,
        /// Emit a machine-readable forecast
        #[arg(long)]
        json: bool,
    },
    /// Preview or open GitHub issues for fallbacks due for removal review
    #[cfg(feature = "github-issues")]
    Issues {
        /// Published release to check (defaults to the latest entry in releases)
        #[arg(long)]
        target: Option<Release>,
        /// Use gh to open issues that do not already exist
        #[arg(long)]
        publish: bool,
    },
}

fn run(cli: Cli) -> Result<()> {
    let root = cli.root.canonicalize().context("resolve repository root")?;
    if matches!(cli.command, Action::Init) {
        let path = root.join(repository::CONFIG);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("create {}", path.display()))?;
        file.write_all(STARTER.as_bytes())?;
        println!("Created {}", path.display());
        return Ok(());
    }

    if let Action::Add(args) = cli.command {
        return args.run(&root);
    }
    if let Action::Retire(args) = cli.command {
        return args.run(&root);
    }
    if let Action::Release { version } = cli.command {
        return release::record(&root, version);
    }
    if let Action::RemovalPrs {
        target,
        base_branch,
        ..
    } = cli.command
    {
        let mut engine = std::process::Command::new("python3");
        engine
            .current_dir(root)
            .args(["-I", "-c", include_str!("removal_prs.py")])
            .arg(std::env::current_exe()?)
            .arg(target.to_string());
        if let Some(base) = base_branch {
            engine.arg(base);
        }
        ensure!(
            engine
                .status()
                .context("run the Piranha removal engine with python3")?
                .success(),
            "removal PR generation failed"
        );
        return Ok(());
    }
    let policy = repository::load(&root)?;
    if let Action::Doctor { target } = cli.command {
        return doctor::run(&root, &policy, target);
    }
    if let Action::Forecast { next, json } = cli.command {
        return forecast::run(policy, next.into(), json);
    }
    let target = &match &cli.command {
        Action::Check { target, .. }
        | Action::Diff { target, .. }
        | Action::Verify { target }
        | Action::Status { target, .. }
        | Action::Explain { target, .. } => policy.release_line(target),
        #[cfg(feature = "github-issues")]
        Action::Issues { target, .. } => {
            let latest = policy
                .releases
                .last()
                .context("no published releases in goldfish.toml")?;
            let target = policy.release_line(target.as_ref().unwrap_or(latest));
            ensure!(
                policy.releases.contains(&target),
                "{target} is not listed as a published release in goldfish.toml"
            );
            target
        }
        Action::Init
        | Action::Doctor { .. }
        | Action::Add(_)
        | Action::Retire(_)
        | Action::Release { .. }
        | Action::RemovalPrs { .. }
        | Action::Forecast { .. } => unreachable!(),
    };
    policy.validate_current_target(target)?;
    match &cli.command {
        Action::Diff {
            base,
            target: requested,
        } => diff::run(&root, base, &policy, requested)?,
        Action::Check { base, .. } => {
            if let Some(base) = base {
                repository::compare_base(&root, base, &policy, target)?;
            }
            repository::check(&policy, &repository::scan(&root)?, target)?;
            if policy.data_changes(target).any(|change| {
                change.retired.as_ref() == Some(target) || &change.introduced == target
            }) {
                verify::run(&root, &policy, target, &mut std::io::stdout())?;
            }
            println!("Compatibility policy passed for {target}");
        }
        Action::Verify { .. } => {
            repository::check(&policy, &repository::scan(&root)?, target)?;
            verify::run(&root, &policy, target, &mut std::io::stdout())?;
        }
        Action::Status {
            verify,
            review_only,
            json,
            ..
        } => status(&root, &policy, target, *verify, *review_only, *json)?,
        Action::Explain { id, json, .. } => explain::run(policy, id, target, *json)?,
        #[cfg(feature = "github-issues")]
        Action::Issues { publish, .. } => github_issues::run(&root, &policy, target, *publish)?,
        Action::Init
        | Action::Doctor { .. }
        | Action::Add(_)
        | Action::Retire(_)
        | Action::Release { .. }
        | Action::RemovalPrs { .. }
        | Action::Forecast { .. } => unreachable!(),
    }
    Ok(())
}

fn status(
    root: &Path,
    policy: &goldfish::policy::Policy,
    target: &Release,
    verify: bool,
    review_only: bool,
    json: bool,
) -> Result<()> {
    let sources = policy
        .sources(target)
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    if !json {
        println!(
            "Target {target}; default direct upgrade sources: {}",
            if sources.is_empty() {
                "none".into()
            } else {
                sources.join(", ")
            }
        );
    }
    let markers = if verify || policy.active_changes(target).next().is_some() {
        repository::scan(root)?
    } else {
        repository::Markers::new()
    };
    if verify {
        repository::check(policy, &markers, target)?;
        if json {
            verify::run(root, policy, target, &mut std::io::stderr())?;
        } else {
            verify::run(root, policy, target, &mut std::io::stdout())?;
        }
    }
    let verification_state = if verify { "executed" } else { "planned" };
    let mut verification_sources = Vec::new();
    if !json {
        println!("Supported verification sources ({verification_state}):");
    }
    for source in policy.verification_sources(target) {
        let reasons = policy.verification_reasons(source, target);
        if !json {
            println!("  {source}: {}", reasons.join("; "));
        }
        verification_sources.push(serde_json::json!({"source": source, "reasons": reasons}));
    }
    if !json && verification_sources.is_empty() {
        println!("  none");
    }
    let mut entries = Vec::new();
    for change in policy.active_changes(target) {
        let due = policy.due_for_review(change, target);
        if review_only && !due {
            continue;
        }
        let id = &change.id;
        let requiring = policy
            .requiring_sources(change, target)
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let (state, action) = match &change.retired {
            Some(retired) if retired < target => ("retired", format!("retired in {retired}")),
            Some(retired) if retired == target && change.kind == ChangeKind::ExternalConsumer => (
                "retirement-declared",
                "retirement declared with external-consumer evidence".into(),
            ),
            Some(retired) if retired == target && verify => (
                "retirement-verified",
                "retirement verified on supported fixtures".into(),
            ),
            Some(retired) if retired == target => (
                "retirement-declared",
                "retirement declared; missing verification in this run".into(),
            ),
            _ if !requiring.is_empty() => {
                ("required", format!("required for {}", requiring.join(", ")))
            }
            _ if change.kind == ChangeKind::ExternalConsumer => (
                "review",
                "external-consumer retirement requires maintainer sign-off".into(),
            ),
            _ => (
                "review",
                "eligible by release window; verify a checkout with the fallback removed".into(),
            ),
        };
        let locations: Vec<_> = markers
            .get(id)
            .into_iter()
            .flatten()
            .map(|m| &m.location)
            .collect();
        if json {
            entries.push(
                serde_json::json!({"id": id, "kind": change.kind, "state": state,
                "window": policy.window_for(change), "requiring_sources": requiring,
                "locations": locations, "action": action, "reason": change.reason}),
            );
        } else {
            println!(
                "{id}: {action}\n  Window: {}\n  {}",
                policy.window_for(change),
                change.reason
            );
            for location in locations {
                println!("  {location}");
            }
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({"target": target, "sources": sources, "changes": entries,
                    "verification": {"state": verification_state, "sources": verification_sources}})
            )?
        );
    } else if review_only
        && !policy
            .active_changes(target)
            .any(|c| policy.due_for_review(c, target))
    {
        println!("No fallbacks are due for removal review at {target}.");
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run(Cli::parse()) {
        eprintln!("goldfish: {error:#}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

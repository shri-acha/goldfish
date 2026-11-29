#[cfg(feature = "github-issues")]
mod github_issues;
mod repository;
mod verify;

use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use goldfish::policy::{ChangeKind, Release};

const STARTER: &str = r#"# Published releases, in order. Add a version here once it is published.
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
    /// Create a starter goldfish.toml
    Init,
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

    let policy = repository::load(&root)?;
    let target = match &cli.command {
        Action::Check { target, .. }
        | Action::Verify { target }
        | Action::Status { target, .. } => target,
        #[cfg(feature = "github-issues")]
        Action::Issues { target, .. } => {
            let latest = policy
                .releases
                .last()
                .context("no published releases in goldfish.toml")?;
            let target = target.as_ref().unwrap_or(latest);
            ensure!(
                policy.releases.contains(target),
                "{target} is not listed as a published release in goldfish.toml"
            );
            target
        }
        Action::Init => unreachable!(),
    };
    policy.validate_target(target)?;
    ensure!(
        policy.releases.last().is_none_or(|last| target >= last),
        "{target} predates the latest published release; use the checkout for that release"
    );
    match &cli.command {
        Action::Check { base, .. } => {
            if let Some(base) = base {
                repository::compare_base(&root, base, &policy, target)?;
            }
            repository::check(&policy, &repository::scan(&root)?, target)?;
            if policy.data_changes(target).any(|change| {
                change.retired.as_ref() == Some(target) || &change.introduced == target
            }) {
                verify::run(&root, &policy, target)?;
            }
            println!("Compatibility policy passed for {target}");
        }
        Action::Verify { .. } => {
            repository::check(&policy, &repository::scan(&root)?, target)?;
            verify::run(&root, &policy, target)?;
        }
        Action::Status { verify, .. } => status(&root, &policy, target, *verify)?,
        #[cfg(feature = "github-issues")]
        Action::Issues { publish, .. } => github_issues::run(&root, &policy, target, *publish)?,
        Action::Init => unreachable!(),
    }
    Ok(())
}

fn status(
    root: &Path,
    policy: &goldfish::policy::Policy,
    target: &Release,
    verify: bool,
) -> Result<()> {
    let sources = policy
        .sources(target)
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    println!(
        "Target {target}; default direct upgrade sources: {}",
        if sources.is_empty() {
            "none".into()
        } else {
            sources.join(", ")
        }
    );
    if verify {
        repository::check(policy, &repository::scan(root)?, target)?;
        verify::run(root, policy, target)?;
    }
    for change in policy.active_changes(target) {
        let id = &change.id;
        let requiring = policy
            .requiring_sources(change, target)
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        match &change.retired {
            Some(retired) if retired < target => println!("{id}: retired in {retired}"),
            Some(retired) if retired == target && change.kind == ChangeKind::ExternalConsumer => {
                println!("{id}: retirement declared with external-consumer evidence")
            }
            Some(retired) if retired == target && verify => {
                println!("{id}: retirement verified on supported fixtures")
            }
            Some(retired) if retired == target => {
                println!("{id}: retirement declared; missing verification in this run")
            }
            _ if change.kind == ChangeKind::ExternalConsumer => {
                println!("{id}: external-consumer retirement requires maintainer sign-off")
            }
            _ if !requiring.is_empty() => println!("{id}: required for {}", requiring.join(", ")),
            _ => println!(
                "{id}: eligible by release window; verify a checkout with the fallback removed"
            ),
        }
        if let Some(window) = change.window {
            println!("  Window override: {window}");
        }
        println!("  {}", change.reason);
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

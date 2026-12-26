mod add;
mod diff;
mod doctor;
mod explain;
mod forecast;
#[cfg(feature = "github-issues")]
mod github_issues;
mod marker;
mod metric;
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
use goldfish::policy::{
    ChangeKind, DuePolicy, MetricStatus, Policy, Release, ReleaseDate, Window, WindowTiming,
};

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
        #[arg(long)]
        as_of: Option<ReleaseDate>,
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
        #[arg(long)]
        as_of: Option<ReleaseDate>,
    },
    /// Diagnose repository readiness without running verification hooks
    Doctor {
        /// Defaults to the latest published release
        #[arg(long)]
        target: Option<Release>,
        #[arg(long)]
        as_of: Option<ReleaseDate>,
    },
    /// Append a published release to goldfish.toml
    Release {
        /// Published stable version (for example, 1.2 or v1.2.3+42)
        version: Release,
        /// Publication date (YYYY-MM-DD); required for time windows unless already recorded
        #[arg(long)]
        date: Option<ReleaseDate>,
    },
    /// Check source markers and verify introductions and retirements due in this release
    Check {
        #[arg(long)]
        target: Release,
        #[arg(long)]
        as_of: Option<ReleaseDate>,
        /// Commit whose policy is the baseline for PR checks
        #[arg(long)]
        base: Option<String>,
        /// Record an analytics count for the target after a successful check (repeatable)
        #[arg(long, value_name = "ID=COUNT")]
        metric: Vec<metric::Observation>,
    },
    /// Run trusted project upgrade commands against supported source releases
    Verify {
        #[arg(long)]
        target: Release,
        #[arg(long)]
        as_of: Option<ReleaseDate>,
    },
    /// Report which changes are still required or can be reviewed for retirement
    Status {
        #[arg(long)]
        target: Option<Release>,
        /// Evaluation date (YYYY-MM-DD)
        #[arg(long)]
        as_of: Option<ReleaseDate>,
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
        target: Option<Release>,
        /// Evaluation date (YYYY-MM-DD)
        #[arg(long)]
        as_of: Option<ReleaseDate>,
        /// Emit a machine-readable explanation
        #[arg(long)]
        json: bool,
    },
    /// Project when fallbacks first become due for removal review in upcoming releases
    Forecast {
        /// Number of upcoming releases to project (1-100)
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=i64::from(forecast::MAX_RELEASES)))]
        next: Option<u8>,
        /// Forecast calendar expirations without assuming new releases
        #[arg(long, conflicts_with_all = ["next", "every_days"], value_parser = clap::value_parser!(u32).range(1..))]
        days: Option<u32>,
        /// Days between projected releases, starting from the latest published release
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        every_days: Option<u32>,
        /// Starting date for a calendar forecast (defaults to UTC today)
        #[arg(long, requires = "days")]
        as_of: Option<ReleaseDate>,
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
        /// Review date without --target (YYYY-MM-DD)
        #[arg(long)]
        as_of: Option<ReleaseDate>,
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
    if let Action::Release { version, date } = cli.command {
        return release::record(&root, version, date);
    }
    if let Action::RemovalPrs {
        target,
        as_of,
        base_branch,
        ..
    } = cli.command
    {
        let mut engine = std::process::Command::new("python3");
        engine
            .current_dir(root)
            .args(["-I", "-c", include_str!("removal_prs.py")])
            .arg(std::env::current_exe()?)
            .arg(target.to_string())
            .arg(as_of.map_or_else(String::new, |date| date.to_string()));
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
    let (mut policy, metric_edit) = match &cli.command {
        Action::Check { target, metric, .. } if !metric.is_empty() => {
            let text = std::fs::read_to_string(root.join(repository::CONFIG))
                .context("read goldfish.toml")?;
            let policy = Policy::parse(&text)?;
            match metric::apply(&policy, &text, target, metric)? {
                Some(updated) => (Policy::parse(&updated)?, Some((text, updated))),
                None => (policy, None),
            }
        }
        _ => (repository::load(&root)?, None),
    };
    if let Action::Doctor { target, as_of } = cli.command {
        return doctor::run(&root, policy, target, as_of);
    }
    if let Action::Forecast {
        next,
        days,
        every_days,
        as_of,
        json,
    } = cli.command
    {
        return match days {
            Some(days) => forecast::calendar(&policy, days, as_of, json),
            None => forecast::run(policy, next.unwrap_or(4).into(), every_days, json),
        };
    }
    let (requested, as_of) = match &cli.command {
        Action::Check { target, as_of, .. }
        | Action::Diff { target, as_of, .. }
        | Action::Verify { target, as_of } => (Some(target), *as_of),
        Action::Status {
            target,
            as_of,
            verify,
            ..
        } => {
            ensure!(
                !verify || target.is_some(),
                "status --verify requires --target"
            );
            (target.as_ref(), *as_of)
        }
        Action::Explain { target, as_of, .. } => (target.as_ref(), *as_of),
        #[cfg(feature = "github-issues")]
        Action::Issues { target, as_of, .. } => (target.as_ref(), *as_of),
        Action::Init
        | Action::Doctor { .. }
        | Action::Add(_)
        | Action::Retire(_)
        | Action::Release { .. }
        | Action::RemovalPrs { .. }
        | Action::Forecast { .. } => unreachable!(),
    };
    let target = &policy.release_line(
        requested
            .or(policy.releases.last())
            .context("no published releases in goldfish.toml; supply --target")?,
    );
    #[cfg(feature = "github-issues")]
    if matches!(cli.command, Action::Issues { .. }) {
        ensure!(
            policy.releases.contains(target),
            "{target} is not listed as a published release in goldfish.toml"
        );
    }
    policy.validate_current_target(target)?;
    let date = if matches!(cli.command, Action::Diff { .. }) {
        policy.date_for_target(target, as_of)?
    } else if requested.is_some() {
        policy.set_target_date(target, as_of)?
    } else {
        policy.review_date(target, as_of)?
    };
    match &cli.command {
        Action::Diff {
            base,
            target: requested,
            ..
        } => diff::run(&root, base, policy, requested, date.or(as_of))?,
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
            enforce_due(&policy, target, date)?;
            if let Some((original, updated)) = metric_edit {
                repository::edit_policy(&root, |current| {
                    ensure!(
                        current == original,
                        "goldfish.toml changed during the check; retry to record metrics"
                    );
                    Ok(Some(updated))
                })?;
                println!("Recorded metric counts for {target} in goldfish.toml");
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
        } => status(&root, &policy, target, date, *verify, *review_only, *json)?,
        Action::Explain { id, json, .. } => explain::run(policy, id, target, date, *json)?,
        #[cfg(feature = "github-issues")]
        Action::Issues { publish, .. } => {
            github_issues::run(&root, &policy, target, date, *publish)?
        }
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

/// Apply `[compat] on_due` to unretired fallbacks due for removal review at `target`.
fn enforce_due(policy: &Policy, target: &Release, date: Option<ReleaseDate>) -> Result<()> {
    let due: Vec<_> = policy.due_changes(target, date).collect();
    if due.is_empty() {
        return Ok(());
    }
    let action =
        |id: &str| format!("remove the fallback and run goldfish retire {id} --target {target}");
    match policy.compat.on_due {
        DuePolicy::Fail => {
            let count = due.len();
            let mut message = format!(
                "{count} fallback{} due for removal review at {target}:",
                if count == 1 { "" } else { "s" }
            );
            for change in &due {
                message.push_str(&format!("\n  {}: {}", change.id, action(&change.id)));
            }
            message.push_str(
                "\nSet on_due = \"warn\" in [compat] to report due fallbacks without failing.",
            );
            anyhow::bail!(message)
        }
        DuePolicy::Warn => {
            let actions = std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true");
            for change in &due {
                let warning = format!(
                    "{} is due for removal review at {target}; {}",
                    change.id,
                    action(&change.id)
                );
                eprintln!("warning: {warning}");
                if actions {
                    println!(
                        "::warning title={}::{}",
                        escape_property("Goldfish due fallback"),
                        escape_data(&warning)
                    );
                }
            }
            Ok(())
        }
    }
}

/// Escape a GitHub Actions workflow command message.
fn escape_data(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// Escape a GitHub Actions workflow command property value.
fn escape_property(value: &str) -> String {
    escape_data(value).replace(':', "%3A").replace(',', "%2C")
}

#[derive(serde::Serialize)]
struct StatusEntry<'a> {
    id: &'a str,
    kind: ChangeKind,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_days: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_metric: Option<MetricStatus<'a>>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    timing: Option<WindowTiming>,
    requiring_sources: Vec<String>,
    locations: Vec<&'a String>,
    action: String,
    reason: &'a str,
}

fn status(
    root: &Path,
    policy: &Policy,
    target: &Release,
    date: Option<ReleaseDate>,
    verify: bool,
    review_only: bool,
    json: bool,
) -> Result<()> {
    let sources = policy
        .sources_on(target, date)
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    if !json {
        if let Some(date) = date {
            println!("Compatibility status as of {date}");
        }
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
    for source in policy.verification_sources_on(target, date) {
        let reasons = policy.verification_reasons(source, target, date);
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
        let due = policy.due_for_review_on(change, target, date);
        if review_only && !due {
            continue;
        }
        let id = &change.id;
        let window = policy.window_for(change);
        let metric = policy.metric_status(change, target);
        let requiring = policy
            .change_sources_on(change, target, date)
            .filter(|source| *source <= &change.last_legacy_writer)
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let (state, action) = match (&change.retired, metric) {
            (Some(retired), _) if retired < target => ("retired", format!("retired in {retired}")),
            (Some(retired), _)
                if retired == target && change.kind == ChangeKind::ExternalConsumer =>
            {
                (
                    "retirement-declared",
                    "retirement declared with external-consumer evidence".into(),
                )
            }
            (Some(retired), _) if retired == target && verify => (
                "retirement-verified",
                "retirement verified on supported fixtures".into(),
            ),
            (Some(retired), _) if retired == target => (
                "retirement-declared",
                "retirement declared; missing verification in this run".into(),
            ),
            (_, Some(metric)) if !metric.is_clear() => (
                "required",
                format!("metric window has not cleared ({metric})"),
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
                format!(
                    "eligible by {} window; verify a checkout with the fallback removed",
                    match window {
                        Window::Releases(_) => "release",
                        Window::Days(_) => "time",
                        Window::Metric(_) => "metric",
                    }
                ),
            ),
        };
        let locations: Vec<_> = markers
            .get(id)
            .into_iter()
            .flatten()
            .map(|m| &m.location)
            .collect();
        let timing = policy.window_timing(change, target, date);
        if json {
            let (window, window_days) = window.fields();
            entries.push(StatusEntry {
                id,
                kind: change.kind,
                state,
                window,
                window_days,
                window_metric: metric,
                timing: window_days.map(|_| timing),
                requiring_sources: requiring,
                locations,
                action,
                reason: &change.reason,
            });
        } else {
            println!("{id}: {action}\n  Window: {window}\n  {}", change.reason);
            if let Some(metric) = metric {
                println!("  Metric observation: {metric}");
            }
            print_window_timing(&timing);
            for location in locations {
                println!("  {location}");
            }
        }
    }
    if json {
        let mut report = serde_json::json!({"target": target, "sources": sources, "changes": entries,
            "verification": {"state": verification_state, "sources": verification_sources}});
        if let Some(date) = date {
            report["as_of"] = serde_json::to_value(date)?;
        }
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if review_only
        && !policy
            .active_changes(target)
            .any(|c| policy.due_for_review_on(c, target, date))
    {
        println!("No fallbacks are due for removal review at {target}.");
    }
    Ok(())
}

fn print_window_timing(timing: &WindowTiming) {
    if let Some(date) = timing.last_legacy_writer_date {
        println!("  Last legacy writer published: {date}");
    }
    if let Some(date) = timing.required_through {
        println!("  Required through: {date}");
    }
    if let Some(date) = timing.review_eligible_on {
        println!("  Review eligible:  {date}");
    }
    if let Some(remaining) = timing.days_remaining {
        println!("  Days until review: {remaining}");
    }
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run(Cli::parse()) {
        eprintln!("goldfish: {error:#}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::{escape_data, escape_property};

    #[test]
    fn escapes_workflow_command_values() {
        assert_eq!(escape_data("50% done\r\nnext"), "50%25 done%0D%0Anext");
        assert_eq!(escape_property("a:b,c%\n"), "a%3Ab%2Cc%25%0A");
    }
}

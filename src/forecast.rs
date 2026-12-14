use anyhow::{Context, Result};
use goldfish::policy::{Policy, Release, ReleaseUnit};
use serde::Serialize;

#[derive(Serialize)]
struct Row {
    target: Release,
    newly_eligible: Vec<String>,
    remaining_required: usize,
}

#[derive(Serialize)]
struct Forecast {
    latest: Release,
    release_unit: ReleaseUnit,
    already_due: Vec<String>,
    releases: Vec<Row>,
}

/// Project review eligibility over the next releases without touching the repository.
fn project(mut policy: Policy, next: usize) -> Result<Forecast> {
    let latest =
        policy.releases.last().cloned().context(
            "no published releases in goldfish.toml; run goldfish release <version> first",
        )?;
    let unit = policy.upgrade.release_unit;
    let mut reported: Vec<bool> = policy
        .changes
        .iter()
        .map(|change| policy.due_for_review(change, &latest))
        .collect();
    let already_due = ids(&policy, &reported);
    let mut releases = Vec::with_capacity(next);
    let mut previous = latest.clone();
    for _ in 0..next {
        let target = previous
            .next(unit)
            .with_context(|| format!("cannot forecast past {previous}: version overflow"))?;
        // Evaluate against the history before the target ships, then record it for the next step.
        let mut newly = vec![false; policy.changes.len()];
        let mut remaining_required = 0;
        for (index, change) in policy.changes.iter().enumerate() {
            if !reported[index] && policy.due_for_review(change, &target) {
                newly[index] = true;
                reported[index] = true;
            }
            if policy.still_required(change, &target) {
                remaining_required += 1;
            }
        }
        releases.push(Row {
            target: target.clone(),
            newly_eligible: ids(&policy, &newly),
            remaining_required,
        });
        policy.releases.push(target.clone());
        previous = target;
    }
    Ok(Forecast {
        latest,
        release_unit: unit,
        already_due,
        releases,
    })
}

fn ids(policy: &Policy, selected: &[bool]) -> Vec<String> {
    policy
        .changes
        .iter()
        .zip(selected)
        .filter(|(_, selected)| **selected)
        .map(|(change, _)| change.id.clone())
        .collect()
}

pub fn run(policy: Policy, next: usize, json: bool) -> Result<()> {
    let forecast = project(policy, next)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&forecast)?);
        return Ok(());
    }
    let unit = match forecast.release_unit {
        ReleaseUnit::Minor => "minor",
        ReleaseUnit::Patch => "patch",
    };
    println!(
        "Forecast after {} ({unit} releases, next {next})",
        forecast.latest
    );
    println!(
        "Already due for removal review at {}: {}",
        forecast.latest,
        if forecast.already_due.is_empty() {
            "none".into()
        } else {
            forecast.already_due.join(", ")
        }
    );
    let width = forecast
        .releases
        .iter()
        .map(|row| row.target.to_string().len())
        .max()
        .unwrap_or(0)
        .max("RELEASE".len());
    println!(
        "{:<width$}  NEWLY ELIGIBLE  REMAINING REQUIRED  IDS",
        "RELEASE"
    );
    for row in &forecast.releases {
        println!(
            "{:<width$}  {:<14}  {:<18}  {}",
            row.target.to_string(),
            row.newly_eligible.len(),
            row.remaining_required,
            list(&row.newly_eligible)
        );
    }
    println!(
        "Assumes each release ships in order under the current policy, with no new changes, retirements or policy edits."
    );
    println!(
        "This is a projection, not sign-off or verification: retiring a fallback still needs retirement evidence or a verified upgrade."
    );
    Ok(())
}

fn list(ids: &[String]) -> String {
    if ids.is_empty() {
        "-".into()
    } else {
        ids.join(", ")
    }
}

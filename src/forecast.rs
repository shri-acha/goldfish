use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Policy, Release, ReleaseDate, ReleaseUnit, Window};
use serde::Serialize;

pub const MAX_RELEASES: u8 = 100;

#[derive(Serialize)]
struct Row {
    target: Release,
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<ReleaseDate>,
    newly_eligible: Vec<String>,
    remaining_required: usize,
}

#[derive(Serialize)]
struct Forecast {
    latest: Release,
    release_unit: ReleaseUnit,
    already_due: Vec<String>,
    releases: Vec<Row>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    time_windows_omitted: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    metric_windows_omitted: bool,
}

/// Evaluate the next release before recording it in the simulated history.
pub fn project_next<T>(
    policy: &mut Policy,
    date: Option<ReleaseDate>,
    evaluate: impl FnOnce(&Policy, Release) -> T,
) -> Option<T> {
    let target = policy.releases.last()?.next(policy.upgrade.release_unit)?;
    if let Some(date) = date {
        policy.release_dates.insert(target.clone(), date);
    }
    let result = evaluate(policy, target.clone());
    policy.releases.push(target);
    Some(result)
}

/// Project review eligibility over the next releases without touching the repository.
fn project(mut policy: Policy, next: usize, every_days: Option<u32>) -> Result<Forecast> {
    let latest =
        policy.releases.last().cloned().context(
            "no published releases in goldfish.toml; run goldfish release <version> first",
        )?;
    let unit = policy.upgrade.release_unit;
    let mut date = every_days
        .map(|_| {
            policy
                .release_dates
                .get(&latest)
                .copied()
                .context("release cadence requires a date for the latest release")
        })
        .transpose()?;
    let time_windows_omitted = every_days.is_none() && policy.uses_time_windows();
    let metric_windows_omitted = policy
        .changes
        .iter()
        .any(|change| change.window_metric.is_some() && change.retired.is_none());
    let selected: Vec<_> = policy
        .changes
        .iter()
        .map(|change| match policy.window_for(change) {
            Window::Releases(_) => true,
            Window::Days(_) => !time_windows_omitted,
            Window::Metric(_) => false,
        })
        .collect();
    let mut reported: Vec<bool> = policy
        .changes
        .iter()
        .zip(&selected)
        .map(|(change, selected)| {
            (*selected || change.window_metric.is_some()) && policy.due_for_review(change, &latest)
        })
        .collect();
    let already_due = ids(&policy, &reported);
    let mut releases = Vec::with_capacity(next);
    let mut previous = latest.clone();
    for _ in 0..next {
        if let Some(days) = every_days {
            date = Some(
                date.and_then(|date| date.checked_add_days(days))
                    .context("release forecast exceeds the supported date range")?,
            );
        }
        let row = project_next(&mut policy, date, |policy, target| {
            let mut newly = vec![false; policy.changes.len()];
            let mut remaining_required = 0;
            for (index, change) in policy.changes.iter().enumerate() {
                if !selected[index] {
                    continue;
                }
                if !reported[index] && policy.due_for_review(change, &target) {
                    newly[index] = true;
                    reported[index] = true;
                }
                if policy.still_required(change, &target) {
                    remaining_required += 1;
                }
            }
            Row {
                target,
                date,
                newly_eligible: ids(policy, &newly),
                remaining_required,
            }
        })
        .with_context(|| format!("cannot forecast past {previous}: version overflow"))?;
        previous = row.target.clone();
        releases.push(row);
    }
    Ok(Forecast {
        latest,
        release_unit: unit,
        already_due,
        releases,
        time_windows_omitted,
        metric_windows_omitted,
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

pub fn run(policy: Policy, next: usize, every_days: Option<u32>, json: bool) -> Result<()> {
    let forecast = project(policy, next, every_days)?;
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
    if forecast.time_windows_omitted {
        println!("Time windows omitted; use forecast --days or provide --every-days.");
    }
    if forecast.metric_windows_omitted {
        println!("Metric windows omitted from projections; future observations are unknown.");
    }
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
        .map(|row| row.target.to_string().len() + if row.date.is_some() { 13 } else { 0 })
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
            row.date.map_or_else(
                || row.target.to_string(),
                |date| format!("{} ({date})", row.target)
            ),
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

pub fn calendar(policy: &Policy, days: u32, as_of: Option<ReleaseDate>, json: bool) -> Result<()> {
    ensure!(
        policy.uses_time_windows(),
        "calendar forecast requires a time window"
    );
    let latest = policy
        .releases
        .last()
        .context("no published releases in goldfish.toml")?;
    let start = policy
        .review_date(latest, as_of)?
        .context("missing review date")?;
    let end = start
        .checked_add_days(days)
        .context("calendar forecast exceeds the supported date range")?;
    let mut already_due = Vec::new();
    let mut dates: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for change in policy
        .active_changes(latest)
        .filter(|c| matches!(policy.window_for(c), Window::Days(_)))
    {
        if policy.due_for_review_on(change, latest, Some(start)) {
            already_due.push(&change.id);
        } else if let Some(date) = policy
            .window_timing(change, latest, Some(start))
            .review_eligible_on
            && date > start
            && date <= end
        {
            dates.entry(date).or_default().push(&change.id);
        }
    }
    if json {
        let dates: Vec<_> = dates
            .into_iter()
            .map(|(date, ids)| serde_json::json!({"date": date, "newly_eligible": ids}))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({"latest": latest, "as_of": start, "through": end, "already_due": already_due, "dates": dates})
            )?
        );
    } else {
        println!("Compatibility forecast for {latest}: {start} through {end} (no new releases)");
        let already_due: Vec<_> = already_due.into_iter().cloned().collect();
        println!("Already due: {}", list(&already_due));
        println!("DATE        IDS");
        for (date, ids) in dates {
            let ids: Vec<_> = ids.into_iter().cloned().collect();
            println!("{date}  {}", list(&ids));
        }
    }
    Ok(())
}

fn list(ids: &[String]) -> String {
    if ids.is_empty() {
        "-".into()
    } else {
        ids.join(", ")
    }
}

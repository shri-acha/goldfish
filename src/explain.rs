use anyhow::{Context, Result};
use goldfish::policy::{
    ChangeKind, MetricStatus, Policy, Release, ReleaseDate, ReleaseUnit, WindowTiming,
};
use serde::Serialize;

use crate::forecast::{MAX_RELEASES, project_next};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum State {
    NotIntroduced,
    Required,
    Review,
    Retired,
}

#[derive(Serialize)]
struct Explanation<'a> {
    id: String,
    kind: ChangeKind,
    target: Release,
    state: State,
    reason: String,
    introduced: Release,
    last_legacy_writer: Release,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_days: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_metric: Option<MetricStatus<'a>>,
    #[serde(flatten)]
    timing: WindowTiming,
    release_unit: ReleaseUnit,
    allow_skipped_releases: bool,
    supported_sources: Vec<Release>,
    requiring_sources: Vec<Release>,
    projected_review: Option<Release>,
    retired: Option<Release>,
    retirement_evidence: Option<String>,
    sign_off_required: bool,
    window_required_for_retirement: bool,
    verification_required: bool,
}

pub fn run(
    mut policy: Policy,
    id: &str,
    target: &Release,
    date: Option<ReleaseDate>,
    json: bool,
) -> Result<()> {
    let index = policy
        .changes
        .iter()
        .position(|change| change.id == id)
        .with_context(|| format!("unknown compatibility change: {id}"))?;
    let change = &policy.changes[index];
    let supported_sources: Vec<_> = policy
        .change_sources_on(change, target, date)
        .cloned()
        .collect();
    let requiring_sources: Vec<_> = supported_sources
        .iter()
        .filter(|source| *source <= &change.last_legacy_writer)
        .cloned()
        .collect();
    let state = if &change.introduced > target {
        State::NotIntroduced
    } else if change
        .retired
        .as_ref()
        .is_some_and(|retired| retired <= target)
    {
        State::Retired
    } else if !policy.window_cleared_on(change, target, date) {
        State::Required
    } else {
        State::Review
    };
    let sign_off_required = change.kind == ChangeKind::ExternalConsumer;
    let (window, window_days) = policy.window_for(change).fields();
    let mut report = Explanation {
        id: change.id.clone(),
        kind: change.kind,
        target: target.clone(),
        state,
        reason: change.reason.clone(),
        introduced: change.introduced.clone(),
        last_legacy_writer: change.last_legacy_writer.clone(),
        window,
        window_days,
        window_metric: None,
        timing: policy.window_timing(change, target, date),
        release_unit: policy.upgrade.release_unit,
        allow_skipped_releases: policy.upgrade.allow_skipped_releases,
        supported_sources,
        requiring_sources: if matches!(state, State::Required) {
            requiring_sources
        } else {
            Vec::new()
        },
        projected_review: policy
            .due_for_review_on(change, target, date)
            .then(|| target.clone()),
        retired: change.retired.clone(),
        retirement_evidence: change.retirement_evidence.clone(),
        sign_off_required,
        window_required_for_retirement: !sign_off_required
            || policy.compat.require_external_consumer_window
            || change.window_metric.is_some(),
        verification_required: !sign_off_required,
    };
    if window.is_some() && report.retired.is_none() && report.projected_review.is_none() {
        report.projected_review = projected_review(&mut policy, index, target);
    }
    report.window_metric = policy.metric_status(&policy.changes[index], target);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print(&report);
    }
    Ok(())
}

fn projected_review(policy: &mut Policy, index: usize, target: &Release) -> Option<Release> {
    for _ in 0..MAX_RELEASES {
        let eligible = project_next(policy, None, |policy, next| {
            (&next >= target && policy.due_for_review(&policy.changes[index], &next))
                .then_some(next)
        })?;
        if eligible.is_some() {
            return eligible;
        }
    }
    None
}

fn print(report: &Explanation<'_>) {
    let state = match report.state {
        State::NotIntroduced => "Not yet introduced",
        State::Required => "Still required",
        State::Review if report.retired.is_some() => "Window clear; retirement already recorded",
        State::Review => "Due for removal review",
        State::Retired => "Retirement recorded",
    };
    let unit = match report.release_unit {
        ReleaseUnit::Minor => "minor",
        ReleaseUnit::Patch => "patch",
    };
    println!("{} at {} — {state}", report.id, report.target);
    println!("\n  {}\n", report.reason);
    println!("  Introduced:         {}", report.introduced);
    println!("  Last legacy writer: {}", report.last_legacy_writer);
    if let Some(window) = report.window {
        println!("  Support window:     {window} {unit} releases");
    } else if let Some(days) = report.window_days {
        println!("  Support window:     {days} days");
    } else if let Some(metric) = report.window_metric {
        println!("  Metric window:      {metric}");
    }
    if let Some(date) = report.timing.as_of {
        println!("  Evaluation date:    {date}");
    }
    crate::print_window_timing(&report.timing);
    if !report.allow_skipped_releases {
        println!("  Skipped upgrades:   Disallowed; only one source is supported");
    }
    if report.window_metric.is_none() {
        println!(
            "  Supported sources:  {}",
            sources(&report.supported_sources)
        );
        println!(
            "  Required by:        {}",
            sources(&report.requiring_sources)
        );
    }
    if let Some(retired) = &report.retired {
        println!("  Recorded retirement: {retired}");
    } else if let Some(review) = &report.projected_review {
        if !matches!(report.state, State::Review) {
            println!("  Projected review:   {review} (assuming sequential releases)");
        }
    } else if report.window.is_some() {
        println!(
            "  Projected review:   No match within {MAX_RELEASES} releases on the latest major line"
        );
    } else if report.window_metric.is_some() {
        println!("  Projected review:   Requires a metric observation at or below the maximum");
    }
    if report.sign_off_required {
        if let Some(evidence) = &report.retirement_evidence {
            println!("  Recorded evidence:  {evidence}");
        } else {
            println!("  Sign-off:           Maintainer sign-off required");
        }
        if matches!(report.state, State::Required) && report.retired.is_none() {
            if report.window_required_for_retirement {
                println!("  Early retirement:   Blocked until the support window clears");
            } else {
                println!("  Early retirement:   Allowed with sign-off");
            }
        }
    } else if report
        .retired
        .as_ref()
        .is_none_or(|retired| retired >= &report.target)
    {
        println!("  Verification:       Verify upgrades with the fallback removed");
    }
}

fn sources(releases: &[Release]) -> String {
    if releases.is_empty() {
        "none".into()
    } else {
        releases
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

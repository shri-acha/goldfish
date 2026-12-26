use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{Context, Result};
use goldfish::policy::{Change, Policy, Release, ReleaseDate};
use serde::Serialize;

use crate::{
    repository::{self, Markers},
    verify,
};

fn fields(
    lines: &mut Vec<String>,
    name: &str,
    old: &impl Serialize,
    new: &impl Serialize,
) -> Result<()> {
    let before = serde_json::to_value(old)?;
    let after = serde_json::to_value(new)?;
    let before = before.as_object().context("expected policy fields")?;
    let after = after.as_object().context("expected policy fields")?;
    for field in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let value = before.get(field).unwrap_or(&serde_json::Value::Null);
        let updated = after.get(field).unwrap_or(&serde_json::Value::Null);
        if field == "retired"
            && value.is_null()
            && let Some(release) = updated.as_str()
        {
            lines.push(format!("Retired {name} in {release}"));
        } else if value != updated {
            lines.push(format!("{name}.{field}: {value} -> {updated}"));
        }
    }
    Ok(())
}

fn declarations(policy: &Policy) -> BTreeMap<&str, &Change> {
    policy
        .changes
        .iter()
        .map(|change| (change.id.as_str(), change))
        .collect()
}

fn locations(markers: &Markers) -> BTreeSet<(&str, &str)> {
    markers
        .iter()
        .flat_map(|(id, entries)| {
            entries
                .iter()
                .map(move |entry| (id.as_str(), entry.location.as_str()))
        })
        .collect()
}

fn sources(releases: impl IntoIterator<Item = impl ToString>) -> String {
    let list = releases
        .into_iter()
        .map(|r| r.to_string())
        .collect::<Vec<_>>();
    if list.is_empty() {
        "none".into()
    } else {
        list.join(", ")
    }
}

pub fn run(
    root: &Path,
    base: &str,
    mut policy: Policy,
    target: &Release,
    date: Option<ReleaseDate>,
) -> Result<()> {
    let oid = repository::base_commit(root, base)?;
    let bytes = repository::git(root, &["show", &format!("{oid}:{}", repository::CONFIG)])?;
    let mut previous =
        Policy::parse(std::str::from_utf8(&bytes)?).context("invalid base policy")?;
    let old_target = &previous.release_line(target);
    let target = &policy.release_line(target);
    let mut lines = Vec::new();
    fields(&mut lines, "upgrade", &previous.upgrade, &policy.upgrade)?;
    fields(&mut lines, "compat", &previous.compat, &policy.compat)?;
    if previous.releases != policy.releases {
        lines.push(format!(
            "Published releases: {} -> {}",
            sources(&previous.releases),
            sources(&policy.releases)
        ));
    }
    for version in previous
        .release_dates
        .keys()
        .chain(policy.release_dates.keys())
        .collect::<BTreeSet<_>>()
    {
        let before = previous.release_dates.get(version);
        let after = policy.release_dates.get(version);
        if before != after {
            let display = |date: Option<&ReleaseDate>| {
                date.map_or_else(|| "none".into(), ToString::to_string)
            };
            lines.push(format!(
                "Release date for {version}: {} -> {}",
                display(before),
                display(after)
            ));
        }
    }
    let old_date = if previous.release_dates.contains_key(old_target) {
        None
    } else {
        date.or_else(|| policy.uses_time_windows().then(ReleaseDate::today))
    };
    previous.set_target_date(old_target, old_date)?;
    policy.set_target_date(target, date)?;
    let policy = &policy;
    if previous.verification != policy.verification {
        lines.push("Verification configuration changed".into());
    }
    if previous.github_issues.as_ref().map(|g| &g.repository)
        != policy.github_issues.as_ref().map(|g| &g.repository)
    {
        lines.push("GitHub issue repository changed".into());
    }
    let old = declarations(&previous);
    let new = declarations(policy);
    for id in old
        .keys()
        .chain(new.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        match (old.get(id), new.get(id)) {
            (None, Some(change)) => {
                lines.push(format!("Added {id} (introduced {})", change.introduced))
            }
            (Some(_), None) => lines.push(format!("Removed declaration {id}")),
            (Some(before), Some(after)) => {
                fields(&mut lines, id, before, after)?;
            }
            _ => unreachable!(),
        }
        let required = |p: &Policy, change: Option<&&Change>, t: &Release| {
            let Some(change) = change.filter(|c| p.still_required(c, t)) else {
                return "none".into();
            };
            p.metric_status(change, t).map_or_else(
                || sources(p.requiring_sources(change, t)),
                |metric| metric.to_string(),
            )
        };
        let before = required(&previous, old.get(id), old_target);
        let after = required(policy, new.get(id), target);
        if before != after {
            lines.push(format!("{id} required by: {before} -> {after}"));
        }
    }
    let base_markers = repository::scan_commit(root, &oid)?;
    let current_markers = repository::scan(root)?;
    let before = locations(&base_markers);
    let after = locations(&current_markers);
    for (id, location) in before.difference(&after) {
        lines.push(format!("- marker {id} at {location}"));
    }
    for (id, location) in after.difference(&before) {
        lines.push(format!("+ marker {id} at {location}"));
    }
    let before = sources(previous.sources(old_target));
    let after = sources(policy.sources(target));
    if before != after {
        lines.push(format!("Direct upgrade sources: {before} -> {after}"));
    }
    println!("Compatibility changes for {target} ({base} -> working tree)");
    if lines.is_empty() {
        println!("No compatibility changes.");
    }
    for line in lines {
        println!("  {line}");
    }
    if previous.verification.is_some()
        || policy.verification.is_some()
        || previous.data_changes(old_target).next().is_some()
        || policy.data_changes(target).next().is_some()
    {
        let a = verify::plan(&previous, old_target);
        let b = verify::plan(policy, target);
        println!(
            "Verification impact:\n  Supported: {} -> {}\n  Rejections: {} -> {}\n  Routes: {} -> {}",
            sources(a.supported),
            sources(b.supported),
            sources(a.excluded),
            sources(b.excluded),
            a.routes.len(),
            b.routes.len()
        );
    }
    Ok(())
}

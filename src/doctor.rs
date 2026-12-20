use std::{collections::BTreeSet, path::Path};

use anyhow::{Result, ensure};
use goldfish::policy::{Policy, Release, ReleaseDate};

use crate::{repository, verify};

pub fn run(
    root: &Path,
    mut policy: Policy,
    target: Option<Release>,
    as_of: Option<ReleaseDate>,
) -> Result<()> {
    println!("OK Policy and release history");
    let Some(target) = target.as_ref().or(policy.releases.last()) else {
        repository::scan(root)?;
        println!("No published releases. Supply --target to check release readiness.");
        return Ok(());
    };
    let target = &policy.release_line(target);
    policy.validate_current_target(target)?;
    policy.set_target_date(target, as_of)?;
    let policy = &policy;
    println!("Checking readiness for {target}");
    let mut problems = Vec::new();
    match repository::scan(root).and_then(|markers| repository::check(policy, &markers, target)) {
        Ok(()) => println!("OK Compatibility markers"),
        Err(error) => problems.push(format!("Markers: {error:#}")),
    }
    if policy.verification.is_some() || policy.data_changes(target).next().is_some() {
        let plan = verify::plan(policy, target);
        match plan.validate(policy, target) {
            Ok(_) => println!("OK Verification configuration"),
            Err(error) => problems.push(error.to_string()),
        }
        let mut tags: BTreeSet<_> = plan.supported.union(&plan.excluded).copied().collect();
        for route in plan.routes {
            tags.extend(&route.releases[..route.releases.len() - 1]);
        }
        for release in tags {
            match verify::resolve_tag(root, release) {
                Ok(_) => println!("OK Tag v{release}"),
                Err(error) => problems.push(error.to_string()),
            }
        }
    } else {
        println!("No upgrade verification configured or required.");
    }
    ensure!(
        problems.is_empty(),
        "readiness problems:\n  {}",
        problems.join("\n  ")
    );
    println!("Ready for {target}. No verification hooks were run.");
    Ok(())
}

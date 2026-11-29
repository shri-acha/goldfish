use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Policy, Release, Verification};

use crate::repository::git;

pub fn run(root: &Path, policy: &Policy, target: &Release) -> Result<()> {
    let verification = policy
        .verification
        .as_ref()
        .context("missing [verification] configuration")?;
    let supported: BTreeSet<_> = policy.verification_sources(target).collect();
    let changes: Vec<_> = policy.data_changes(target).collect();
    for change in &changes {
        let id = &change.id;
        ensure!(
            change
                .migration
                .as_ref()
                .is_some_and(|id| !id.trim().is_empty()),
            "{id}: an eager migration ID is required"
        );
        ensure!(
            verification.legacy_present.contains_key(id),
            "{id}: a legacy_present assertion is required"
        );
        ensure!(
            verification.assertions.contains_key(id),
            "{id}: a verification assertion is required"
        );
    }
    // Start with the last shipped legacy writer when it is supported, or when no
    // release can still exercise the legacy case on a supported path.
    let witnesses: Vec<_> = changes
        .iter()
        .map(|change| {
            supported
                .iter()
                .rev()
                .copied()
                .find(|source| *source <= &change.last_legacy_writer)
                .unwrap_or(&change.last_legacy_writer)
        })
        .collect();
    let mut excluded: BTreeSet<_> = witnesses
        .iter()
        .copied()
        .filter(|source| !supported.contains(source))
        .collect();
    excluded.extend(
        policy
            .releases
            .iter()
            .rev()
            .find(|source| *source < target && !supported.contains(source)),
    );
    ensure!(
        !supported.is_empty() || !excluded.is_empty(),
        "no shipped source releases to verify for {target}"
    );
    ensure!(
        excluded.is_empty() || verification.rejection.is_some(),
        "missing [verification.rejection] configuration for excluded source releases"
    );

    for source in supported.iter().chain(&excluded) {
        let fixture = Fixture::prepare(root, verification, source, target)?;
        for (change, witness) in changes.iter().zip(&witnesses) {
            if witness == source {
                fixture.checked(
                    &format!("legacy_present {}", change.id),
                    &verification.legacy_present[&change.id],
                )?;
                println!("Confirmed legacy data for {} from {source}", change.id);
            }
        }
        if excluded.contains(source) {
            let rejection = verification.rejection.as_ref().unwrap();
            let before = fixture.checked("snapshot before rejection", &rejection.snapshot)?;
            let output = fixture.execute("reject unsupported upgrade", &verification.upgrade)?;
            let stderr = String::from_utf8_lossy(&output.stderr);
            ensure!(
                output.status.code() == Some(i32::from(rejection.exit_code))
                    && stderr.lines().any(|line| line == rejection.diagnostic),
                "{source} -> {target}: expected unsupported upgrade to exit with {} and report {:?} on stderr, got {}:\n{stderr}",
                rejection.exit_code,
                rejection.diagnostic,
                output.status
            );
            let after = fixture.checked("snapshot after rejection", &rejection.snapshot)?;
            ensure!(
                before == after,
                "{source} -> {target}: rejected upgrade changed stored data"
            );
            println!("Verified rejection of {source} -> {target} (stored data unchanged)");
            continue;
        }

        let assertions = || -> Result<()> {
            for change in &changes {
                fixture.checked(
                    &format!("assert {}", change.id),
                    &verification.assertions[&change.id],
                )?;
            }
            Ok(())
        };
        fixture.checked("upgrade", &verification.upgrade)?;
        assertions()?;
        let first = fixture.checked("snapshot after upgrade", &verification.snapshot)?;
        fixture.checked("retry upgrade", &verification.upgrade)?;
        assertions()?;
        let second = fixture.checked("snapshot after retry", &verification.snapshot)?;
        ensure!(
            first == second,
            "{source} -> {target}: snapshot changed after retrying upgrade"
        );
        println!("Verified {source} -> {target} (including retry)");
    }
    Ok(())
}

struct Fixture<'a> {
    root: &'a Path,
    source: &'a Release,
    target: &'a Release,
    work: tempfile::TempDir,
    checkout: PathBuf,
}

impl<'a> Fixture<'a> {
    fn prepare(
        root: &'a Path,
        verification: &Verification,
        source: &'a Release,
        target: &'a Release,
    ) -> Result<Self> {
        let work = tempfile::tempdir().context("create isolated upgrade fixture directory")?;
        let checkout = work.path().join("source");
        let tag = format!("refs/tags/v{source}");
        let commit = git(
            root,
            &["rev-parse", "--verify", &format!("{tag}^{{commit}}")],
        )
        .with_context(|| {
            format!(
                "{source} -> {target}, prepare: missing source tag v{source}; fetch release tags"
            )
        })?;
        let commit = std::str::from_utf8(&commit)?.trim();
        // A disposable clone avoids leaving Git worktree registrations on interrupted runs.
        git(
            root,
            &[
                "clone",
                "--quiet",
                "--no-hardlinks",
                "--no-checkout",
                "--",
                ".",
                checkout.to_str().context("fixture path is not UTF-8")?,
            ],
        )?;
        git(&checkout, &["checkout", "--quiet", "--detach", commit])?;
        let fixture = Self {
            root,
            source,
            target,
            work,
            checkout,
        };
        std::fs::create_dir(fixture.work.path().join("data"))?;
        fixture.checked("prepare", &verification.prepare)?;
        println!("Prepared {source} fixture from {tag} at {commit}");
        Ok(fixture)
    }

    fn execute(&self, name: &str, argv: &[String]) -> Result<Output> {
        Command::new(&argv[0])
            .args(&argv[1..])
            .current_dir(self.root)
            .env("GOLDFISH_SOURCE", self.source.to_string())
            .env("GOLDFISH_TARGET", self.target.to_string())
            .env("GOLDFISH_SOURCE_DIR", &self.checkout)
            .env("GOLDFISH_WORK_DIR", self.work.path().join("data"))
            .output()
            .with_context(|| {
                format!(
                    "{} -> {}, {name}: run {}",
                    self.source, self.target, argv[0]
                )
            })
    }

    fn checked(&self, name: &str, argv: &[String]) -> Result<Vec<u8>> {
        let output = self.execute(name, argv)?;
        ensure!(
            output.status.success(),
            "{} -> {}, {name}: {}\n{}{}",
            self.source,
            self.target,
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(output.stdout)
    }
}

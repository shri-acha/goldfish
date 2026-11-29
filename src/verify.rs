use std::{
    path::Path,
    process::{Command, Output},
};

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Policy, Release};

pub fn run(root: &Path, policy: &Policy, target: &Release) -> Result<()> {
    let verification = policy
        .verification
        .as_ref()
        .context("missing [verification] configuration")?;
    let sources: Vec<_> = policy.verification_sources(target).collect();
    ensure!(
        !sources.is_empty(),
        "no supported source releases to verify for {target}"
    );
    for change in policy.active_changes(target) {
        if change.retired.as_ref() == Some(target) {
            ensure!(
                verification.assertions.contains_key(&change.id),
                "{}: retiring a change requires a verification assertion",
                change.id
            );
        }
    }
    for source in sources {
        let work = tempfile::tempdir().context("create isolated upgrade fixture directory")?;
        let source = source.to_string();
        let target_version = target.to_string();
        let execute = |name: &str, argv: &[String]| -> Result<Output> {
            let output = Command::new(&argv[0])
                .args(&argv[1..])
                .current_dir(root)
                .env("GOLDFISH_SOURCE", &source)
                .env("GOLDFISH_TARGET", &target_version)
                .env("GOLDFISH_WORK_DIR", work.path())
                .output()
                .with_context(|| format!("{source} -> {target}, {name}: run {}", argv[0]))?;
            ensure!(
                output.status.success(),
                "{source} -> {target}, {name}: {}\n{}{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(output)
        };
        let assertions = || -> Result<()> {
            for change in policy.active_changes(target).filter(|change| {
                change
                    .retired
                    .as_ref()
                    .is_none_or(|retired| retired >= target)
            }) {
                if let Some(argv) = verification.assertions.get(&change.id) {
                    execute(&format!("assert {}", change.id), argv)?;
                }
            }
            Ok(())
        };
        execute("prepare", &verification.prepare)?;
        execute("upgrade", &verification.upgrade)?;
        assertions()?;
        let first = execute("snapshot after upgrade", &verification.snapshot)?.stdout;
        execute("retry upgrade", &verification.upgrade)?;
        assertions()?;
        let second = execute("snapshot after retry", &verification.snapshot)?.stdout;
        ensure!(
            first == second,
            "{source} -> {target}: snapshot changed after retrying upgrade"
        );
        println!("Verified {source} -> {target} (including retry)");
    }
    Ok(())
}

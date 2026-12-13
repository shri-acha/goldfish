use std::{
    collections::BTreeSet,
    ffi::OsStr,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use anyhow::{Context, Result, anyhow, ensure};
use goldfish::policy::{Policy, Release, Verification};

use crate::repository::git;

pub fn run(root: &Path, policy: &Policy, target: &Release, progress: &mut dyn Write) -> Result<()> {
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
        let mut fixture = Fixture::prepare(root, verification, source, target)?;
        writeln!(
            progress,
            "Prepared {source} fixture from refs/tags/v{source} at {}",
            fixture.commit
        )?;
        for (change, witness) in changes.iter().zip(&witnesses) {
            if witness == source {
                fixture.checked(
                    &format!("legacy_present {}", change.id),
                    &verification.legacy_present[&change.id],
                )?;
                writeln!(
                    progress,
                    "Confirmed legacy data for {} from {source}",
                    change.id
                )?;
            }
        }
        if excluded.contains(source) {
            let rejection = verification.rejection.as_ref().unwrap();
            let before = fixture.checked("snapshot before rejection", &rejection.snapshot)?;
            fixture.check_hook("reject unsupported upgrade", &verification.upgrade, |output| {
                let stderr = String::from_utf8_lossy(&output.stderr);
                ensure!(
                    output.status.code() == Some(i32::from(rejection.exit_code))
                        && stderr.lines().any(|line| line == rejection.diagnostic),
                    "expected unsupported upgrade to exit with {} and report {:?} on stderr, got {}:\n{stderr}",
                    rejection.exit_code,
                    rejection.diagnostic,
                    output.status
                );
                Ok(())
            })?;
            let hook = "snapshot after rejection";
            let after = fixture.checked(hook, &rejection.snapshot)?;
            if before != after {
                return Err(fixture.retain_failure(
                    hook,
                    &rejection.snapshot,
                    anyhow!("rejected upgrade changed stored data"),
                ));
            }
            writeln!(
                progress,
                "Verified rejection of {source} -> {target} (stored data unchanged)"
            )?;
            continue;
        }

        let assertions = |fixture: &mut Fixture<'_>| -> Result<()> {
            for change in &changes {
                fixture.checked(
                    &format!("assert {}", change.id),
                    &verification.assertions[&change.id],
                )?;
            }
            Ok(())
        };
        fixture.checked("upgrade", &verification.upgrade)?;
        assertions(&mut fixture)?;
        let first = fixture.checked("snapshot after upgrade", &verification.snapshot)?;
        fixture.checked("retry upgrade", &verification.upgrade)?;
        assertions(&mut fixture)?;
        let hook = "snapshot after retry";
        let second = fixture.checked(hook, &verification.snapshot)?;
        if first != second {
            return Err(fixture.retain_failure(
                hook,
                &verification.snapshot,
                anyhow!("snapshot changed after retrying upgrade"),
            ));
        }
        writeln!(progress, "Verified {source} -> {target} (including retry)")?;
    }
    Ok(())
}

struct Fixture<'a> {
    root: &'a Path,
    source: &'a Release,
    target: &'a Release,
    commit: String,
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
        let tmp = std::env::temp_dir()
            .canonicalize()
            .context("resolve temporary directory")?;
        let work =
            tempfile::tempdir_in(tmp).context("create isolated upgrade fixture directory")?;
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
        let mut fixture = Self {
            root,
            source,
            target,
            commit: commit.into(),
            work,
            checkout,
        };
        std::fs::create_dir(fixture.work.path().join("data"))?;
        fixture.checked("prepare", &verification.prepare)?;
        Ok(fixture)
    }

    fn command(&self, argv: &[String]) -> Command {
        let mut command = Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(self.root)
            .env("GOLDFISH_SOURCE", self.source.to_string())
            .env("GOLDFISH_TARGET", self.target.to_string())
            .env("GOLDFISH_SOURCE_DIR", &self.checkout)
            .env("GOLDFISH_WORK_DIR", self.work.path().join("data"));
        command
    }

    fn check_hook<T>(
        &mut self,
        name: &str,
        argv: &[String],
        check: impl FnOnce(Output) -> Result<T>,
    ) -> Result<T> {
        self.command(argv)
            .output()
            .with_context(|| format!("run {}", argv[0]))
            .and_then(check)
            .map_err(|error| self.retain_failure(name, argv, error))
    }

    fn checked(&mut self, name: &str, argv: &[String]) -> Result<Vec<u8>> {
        self.check_hook(name, argv, |output| {
            ensure!(
                output.status.success(),
                "{}\n{}{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(output.stdout)
        })
    }

    fn retain_failure(
        &mut self,
        name: &str,
        argv: &[String],
        error: anyhow::Error,
    ) -> anyhow::Error {
        self.work.disable_cleanup(true);
        let command = self.command(argv);
        let mut replay = format!("(cd {} && export", bash_quote(self.root.as_os_str()));
        for (key, value) in command.get_envs() {
            replay.push_str(&format!(
                " {}={}",
                key.to_string_lossy(),
                bash_quote(value.unwrap())
            ));
        }
        replay.push_str(" && exec --");
        for arg in std::iter::once(command.get_program()).chain(command.get_args()) {
            replay.push(' ');
            replay.push_str(&bash_quote(arg));
        }
        replay.push(')');
        anyhow!(
            "{} -> {}, {name} failed (source commit {}): {error:#}\nRetained fixture: {}\nReplay in Bash:\n{replay}",
            self.source,
            self.target,
            self.commit,
            self.work.path().display(),
        )
    }
}

fn bash_quote(value: &OsStr) -> String {
    if let Some(text) = value
        .to_str()
        .filter(|text| !text.chars().any(char::is_control))
    {
        return format!("'{}'", text.replace('\'', "'\\''"));
    }
    // Keep even arguments with control characters or non-UTF-8 paths on one shell line.
    let escaped: String = value
        .as_encoded_bytes()
        .iter()
        .map(|byte| format!("\\x{byte:02x}"))
        .collect();
    format!("$'{escaped}'")
}

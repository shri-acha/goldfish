use std::{
    collections::BTreeSet,
    ffi::OsStr,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use anyhow::{Context, Result, anyhow, ensure};
use goldfish::policy::{Change, Policy, Release, Verification, VerificationRoute};

use crate::repository::git;

pub struct Plan<'a> {
    pub supported: BTreeSet<&'a Release>,
    pub excluded: BTreeSet<&'a Release>,
    pub routes: Vec<&'a VerificationRoute>,
    changes: Vec<&'a Change>,
    witnesses: Vec<&'a Release>,
}

impl Plan<'_> {
    pub fn validate<'a>(&self, policy: &'a Policy, target: &Release) -> Result<&'a Verification> {
        let verification = policy
            .verification
            .as_ref()
            .context("missing [verification] configuration")?;
        for change in &self.changes {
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
        ensure!(
            !self.supported.is_empty() || !self.excluded.is_empty(),
            "no shipped source releases to verify for {target}"
        );
        ensure!(
            self.excluded.is_empty() || verification.rejection.is_some(),
            "missing [verification.rejection] configuration for excluded source releases"
        );
        Ok(verification)
    }
}

pub fn plan<'a>(policy: &'a Policy, target: &'a Release) -> Plan<'a> {
    let supported: BTreeSet<_> = policy.verification_sources(target).collect();
    let changes: Vec<_> = policy.data_changes(target).collect();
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
    let routes: Vec<_> = policy
        .verification
        .iter()
        .flat_map(|verification| &verification.routes)
        .filter(|route| route.releases.last() == Some(target))
        .collect();
    excluded.extend(
        routes
            .iter()
            .map(|route| &route.releases[0])
            .filter(|source| !supported.contains(source)),
    );
    Plan {
        supported,
        excluded,
        routes,
        changes,
        witnesses,
    }
}

pub fn run(root: &Path, policy: &Policy, target: &Release, progress: &mut dyn Write) -> Result<()> {
    let plan = plan(policy, target);
    let verification = plan.validate(policy, target)?;
    let Plan {
        supported,
        excluded,
        routes,
        changes,
        witnesses,
    } = plan;

    for source in supported.iter().chain(&excluded) {
        let mut fixture = Fixture::prepare(root, verification, source, target, progress)?;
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

        fixture.verify_hop(verification, &changes, None, progress)?;
    }
    for route in routes {
        let mut fixture =
            Fixture::prepare(root, verification, &route.releases[0], target, progress)?;
        for intermediate in &route.releases[1..route.releases.len() - 1] {
            fixture.target = intermediate;
            fixture.destination = fixture.work.path().join(format!("v{intermediate}"));
            let commit = checkout_tag(root, intermediate, &fixture.destination)?;
            writeln!(progress, "Route intermediate v{intermediate} at {commit}")?;
            fixture.verify_hop(verification, &[], Some(&route.assertion), progress)?;
            fixture.source = intermediate;
            fixture.checkout = fixture.destination.clone();
            fixture.commit = commit;
        }
        fixture.target = target;
        fixture.destination = root.to_owned();
        fixture.verify_hop(verification, &changes, Some(&route.assertion), progress)?;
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
    destination: PathBuf,
}

impl<'a> Fixture<'a> {
    fn prepare(
        root: &'a Path,
        verification: &Verification,
        source: &'a Release,
        target: &'a Release,
        progress: &mut dyn Write,
    ) -> Result<Self> {
        let tmp = std::env::temp_dir()
            .canonicalize()
            .context("resolve temporary directory")?;
        let work =
            tempfile::tempdir_in(tmp).context("create isolated upgrade fixture directory")?;
        let checkout = work.path().join("source");
        let commit = checkout_tag(root, source, &checkout)
            .with_context(|| format!("{source} -> {target}, prepare"))?;
        let mut fixture = Self {
            root,
            source,
            target,
            commit,
            work,
            checkout,
            destination: root.to_owned(),
        };
        std::fs::create_dir(fixture.work.path().join("data"))?;
        fixture.checked("prepare", &verification.prepare)?;
        writeln!(
            progress,
            "Prepared {source} fixture from refs/tags/v{source} at {}",
            fixture.commit
        )?;
        Ok(fixture)
    }

    fn verify_hop(
        &mut self,
        verification: &Verification,
        changes: &[&Change],
        route_assertion: Option<&[String]>,
        progress: &mut dyn Write,
    ) -> Result<()> {
        let mut pass = |upgrade, snapshot| -> Result<Vec<u8>> {
            self.checked(upgrade, &verification.upgrade)?;
            if let Some(assertion) = route_assertion {
                self.checked("route assertion", assertion)?;
            }
            for change in changes {
                self.checked(
                    &format!("assert {}", change.id),
                    &verification.assertions[&change.id],
                )?;
            }
            self.checked(snapshot, &verification.snapshot)
        };
        let first = pass("upgrade", "snapshot after upgrade")?;
        let second = pass("retry upgrade", "snapshot after retry")?;
        if first != second {
            return Err(self.retain_failure(
                "snapshot after retry",
                &verification.snapshot,
                anyhow!("snapshot changed after retrying upgrade"),
            ));
        }
        writeln!(
            progress,
            "Verified {} -> {} (including retry)",
            self.source, self.target
        )?;
        Ok(())
    }

    fn command(&self, name: &str, argv: &[String]) -> Command {
        let mut command = Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(if matches!(name, "upgrade" | "retry upgrade") {
                self.destination.as_path()
            } else {
                self.root
            })
            .env("GOLDFISH_TARGET_DIR", &self.destination)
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
        self.command(name, argv)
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
        let command = self.command(name, argv);
        let mut replay = format!(
            "(cd {} && export",
            bash_quote(command.get_current_dir().unwrap().as_os_str())
        );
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

pub fn resolve_tag(root: &Path, release: &Release) -> Result<String> {
    let tag = format!("refs/tags/v{release}");
    let bytes = git(
        root,
        &["rev-parse", "--verify", &format!("{tag}^{{commit}}")],
    )
    .with_context(|| format!("missing source tag v{release}; fetch release tags"))?;
    Ok(std::str::from_utf8(&bytes)?.trim().to_owned())
}

fn checkout_tag(root: &Path, release: &Release, checkout: &Path) -> Result<String> {
    let commit = resolve_tag(root, release)?;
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
    git(checkout, &["checkout", "--quiet", "--detach", &commit])?;
    Ok(commit)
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

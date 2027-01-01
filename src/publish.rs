use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::Path,
    process::Command,
};

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Policy, Release, ReleaseDate};

use crate::{check, release, repository};

#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("mode").required(true).args(["version", "list"])))]
pub struct Publish {
    /// Stable build version (for example, 1.4.3+42)
    version: Option<String>,
    /// Artifact tag to pass to the publish commands (for example, a Docker image tag)
    #[arg(long, requires = "version", value_parser = parse_tag)]
    tag: Option<String>,
    /// Publishing destination (defaults to publish.default)
    #[arg(long, requires = "version")]
    to: Option<String>,
    /// List publishing destinations
    #[arg(long)]
    list: bool,
    /// Show the publishing plan without running checks or commands
    #[arg(long, requires = "version", conflicts_with = "yes")]
    dry_run: bool,
    /// Publish without an interactive confirmation
    #[arg(long, requires = "version")]
    yes: bool,
}

impl Publish {
    pub fn run(&self, root: &Path) -> Result<()> {
        let path = root.join(repository::CONFIG);
        let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let policy = Policy::parse(&text)?;
        let publish = policy.publish.as_ref();
        if self.list {
            match publish {
                Some(publish) if !publish.destinations.is_empty() => {
                    for (name, destination) in &publish.destinations {
                        print!("{name}");
                        if publish.default.as_ref() == Some(name) {
                            print!(" (default)");
                        }
                        if let Some(description) = &destination.description {
                            print!(": {description}");
                        }
                        println!();
                    }
                }
                _ => println!("No publish destinations configured"),
            }
            return Ok(());
        }

        let publish = publish.context("no publish destinations configured in goldfish.toml")?;
        let name = self
            .to
            .as_ref()
            .or(publish.default.as_ref())
            .context("specify --to or configure publish.default")?;
        let destination = publish
            .destinations
            .get(name)
            .with_context(|| format!("unknown publish destination: {name}"))?;
        let version = self.version.as_deref().context("missing build version")?;
        let target = policy.release_line(
            &version
                .parse::<Release>()
                .context("invalid build version")?,
        );
        policy.validate_current_target(&target)?;

        let record = destination.record_release.unwrap_or(publish.record_release);
        let [build, deploy, healthcheck, finalize, post_publish] = destination.stages();
        let publish_stages = [build, deploy, healthcheck];
        let tag = self.tag.as_deref().unwrap_or(version);
        let publication_date = ReleaseDate::today();
        let new_release = !policy.releases.contains(&target);
        let date =
            policy.date_for_target(&target, (record && new_release).then_some(publication_date))?;
        // Validate the full edit before any command can publish externally.
        let release_edit = if record {
            release::record_edit(
                text.clone(),
                &policy,
                &target,
                new_release.then_some(publication_date),
            )?
        } else {
            None
        };

        if self.dry_run {
            println!("Would publish {version} to {name} (compatibility release {target})");
            println!("Artifact tag: {tag}");
            if publish.require_clean_tree {
                println!("Preflight: require a clean Git working tree");
            }
            if publish.require_check {
                println!("Check: run Goldfish compatibility checks for {target}");
            }
            for (stage, commands) in publish_stages {
                for command in commands {
                    println!("{stage}: {command}");
                }
            }
            if !finalize.1.is_empty() {
                println!("Finalize: confirm after verification, or use --yes with a healthcheck");
                for command in finalize.1 {
                    println!("finalize: {command}");
                }
            }
            if release_edit.is_some() {
                println!("Record: {target} in goldfish.toml");
            } else if record {
                println!("Record: {target} is already listed in goldfish.toml");
            }
            for command in post_publish.1 {
                println!("post_publish: {command}");
            }
            return Ok(());
        }

        ensure!(
            !self.yes || finalize.1.is_empty() || !healthcheck.1.is_empty(),
            "--yes requires a healthcheck when finalize commands are configured"
        );
        if !self.yes {
            ensure!(
                io::stdin().is_terminal(),
                "non-interactive publishing requires --yes"
            );
            ensure!(
                confirm(&format!("Publish {version} to {name}?"))?,
                "publishing cancelled"
            );
        }
        if release_edit.is_some() {
            ensure!(
                fs::symlink_metadata(&path)?.is_file(),
                "goldfish.toml must be a regular file to record a release"
            );
        }
        let commit = repository::base_commit(root, "HEAD")?;
        if publish.require_clean_tree {
            require_clean_tree(root)?;
        }
        if publish.require_check {
            // Use the same date-adjusted policy as the standalone check command.
            let mut checked_policy = Policy::parse(&text)?;
            checked_policy.set_target_date(&target, date)?;
            check(root, &checked_policy, &target, date)?;
        }

        ensure!(
            fs::read_to_string(&path)? == text,
            "goldfish.toml changed during preflight"
        );
        let previous = policy
            .releases
            .iter()
            .rev()
            .find(|release| *release < &target)
            .map(ToString::to_string)
            .unwrap_or_default();
        let target_string = target.to_string();
        let run_stage = |stage: &str, commands: &[String]| -> Result<()> {
            for (index, script) in commands.iter().enumerate() {
                let step = index + 1;
                println!("{name}: {stage} {step}/{}", commands.len());
                let status = Command::new("sh")
                    .current_dir(root)
                    .env("GOLDFISH_ROOT", root)
                    .env("GOLDFISH_VERSION", version)
                    .env("GOLDFISH_TAG", tag)
                    .env("GOLDFISH_TARGET", &target_string)
                    .env("GOLDFISH_DESTINATION", name)
                    .env("GOLDFISH_COMMIT", &commit)
                    .env("GOLDFISH_PREVIOUS_VERSION", &previous)
                    .args(["-ec", script])
                    .status()
                    .with_context(|| format!("{name}: start {stage} command {step} using sh"))?;
                ensure!(
                    status.success(),
                    "{name}: {stage} command {step} failed: {status}"
                );
            }
            Ok(())
        };
        run_stage(build.0, build.1)?;
        if publish.require_clean_tree {
            require_clean_tree(root).context("working tree changed before deployment")?;
            ensure!(
                repository::base_commit(root, "HEAD")? == commit,
                "HEAD changed before deployment; expected {commit}"
            );
        }
        run_stage(deploy.0, deploy.1)?;
        run_stage(healthcheck.0, healthcheck.1).with_context(|| {
            format!("{version} was deployed to {name}, but the health check failed; release history was not changed")
        })?;
        if !finalize.1.is_empty() {
            if !self.yes {
                ensure!(
                    confirm(&format!(
                        "After verifying the deployment, finalize {version} on {name}?"
                    ))?,
                    "{version} was deployed to {name} but left unfinalized; release history was not changed"
                );
            }
            run_stage(finalize.0, finalize.1).with_context(|| {
                format!("{version} was deployed to {name}, but finalization failed; release history was not changed")
            })?;
        }
        if let Some(edit) = release_edit {
            repository::edit_policy(root, |current| {
                ensure!(current == text, "goldfish.toml changed during publishing");
                Ok(Some(edit))
            }).with_context(|| format!(
                "{version} was deployed to {name}, but recording release {target} failed; review goldfish.toml before running goldfish release {target} --date {publication_date}"
            ))?;
            println!("Recorded release {target} in goldfish.toml");
        }
        run_stage(post_publish.0, post_publish.1).with_context(|| {
            format!("{version} was deployed to {name}, but post-publish failed")
        })?;
        println!("Published {version} to {name}");
        Ok(())
    }
}

fn require_clean_tree(root: &Path) -> Result<()> {
    let status = repository::git(
        root,
        &[
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ],
    )?;
    ensure!(
        status.is_empty(),
        "publishing requires a clean Git working tree"
    );
    Ok(())
}

fn parse_tag(tag: &str) -> Result<String> {
    let mut bytes = tag.bytes();
    ensure!(
        tag.len() <= 128
            && bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')),
        "expected a Docker-compatible artifact tag"
    );
    Ok(tag.to_owned())
}

fn confirm(prompt: &str) -> Result<bool> {
    eprint!("{prompt} [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

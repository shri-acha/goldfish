use std::{path::Path, process::Command};

use anyhow::{Context, Result, ensure};
use goldfish::policy::{ChangeKind, Policy, Release, ReleaseDate};

use crate::repository;

pub fn run(
    root: &Path,
    policy: &Policy,
    target: &Release,
    date: Option<ReleaseDate>,
    publish: bool,
) -> Result<()> {
    let config = policy
        .github_issues
        .as_ref()
        .context("missing [github_issues] configuration")?;
    let repo = &config.repository;
    let valid_part = |value: &str| {
        !value.is_empty()
            && value != "."
            && value != ".."
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    ensure!(
        repo.split_once('/')
            .is_some_and(|(owner, name)| valid_part(owner) && valid_part(name)),
        "github_issues.repository must be a GitHub owner/repository"
    );

    let markers = repository::scan(root)?;
    repository::check(policy, &markers, target)?;
    let candidates: Vec<_> = policy
        .active_changes(target)
        .filter(|change| policy.due_for_review_on(change, target, date))
        .collect();
    if candidates.is_empty() {
        println!("No fallbacks are due for removal review at {target}.");
        return Ok(());
    }
    let sources = policy
        .verification_sources_on(target, date)
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let sources = if sources.is_empty() {
        "none".to_owned()
    } else {
        sources.join(", ")
    };

    let existing = if publish {
        // Read all pages and states, so a closed issue doesn't get reopened as a duplicate.
        gh(
            root,
            &[
                "api",
                "--hostname",
                "github.com",
                "--paginate",
                &format!("repos/{repo}/issues?state=all&per_page=100"),
                "--jq",
                r#".[] | select(has("pull_request") | not) | .body | strings | split("\n")[0]"#,
            ],
        )?
    } else {
        String::new()
    };

    for change in candidates {
        let id = &change.id;
        let key = format!("<!-- goldfish:retirement:{id} -->");
        if existing.lines().any(|line| line == key) {
            println!("{id}: issue already exists in {repo}.");
            continue;
        }
        let title = format!("Review removal of {id}");
        let excerpts = markers.get(id).map_or_else(
            || "No marked code found.".to_owned(),
            |markers| {
                markers
                    .iter()
                    .map(|marker| {
                        let location = marker.location.replace('\n', "\\n").replace('\r', "\\r");
                        let fence = backtick_fence(&location, 1);
                        format!(
                            "{fence} {location} {fence}\n\n{}",
                            code_block(&marker.excerpt)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n")
            },
        );
        let evidence = match change.kind {
            ChangeKind::PersistedData => format!(
                "Upgrade sources to verify: {sources}\n\nVerify supported upgrades and unsupported-upgrade rejection with the fallback removed."
            ),
            ChangeKind::ExternalConsumer => "Get maintainer sign-off and record a link to the retirement evidence. App upgrade tests cannot establish client compatibility.".into(),
        };
        let body = format!(
            "{key}\n\nTarget release: {target}\n\nCompatibility window: {}\n\nLast legacy writer: {}\n\nReason: {}\n\nMarked code excerpts:\n\n{excerpts}\n\n{evidence}\n",
            policy.window_for(change),
            change.last_legacy_writer,
            change.reason
        );
        let body = match date {
            Some(date) => format!(
                "{body}\nReview evaluated as of {date}. Run release checks against the planned retirement release.\n"
            ),
            None => body,
        };
        if publish {
            let url = gh(
                root,
                &[
                    "api",
                    "--hostname",
                    "github.com",
                    "--method",
                    "POST",
                    &format!("repos/{repo}/issues"),
                    "-f",
                    &format!("title={title}"),
                    "-f",
                    &format!("body={body}"),
                    "--jq",
                    ".html_url",
                ],
            )?;
            println!("{id}: {}", url.trim());
        } else {
            println!("Would propose in {repo}: {title}\n\n{body}");
        }
    }
    Ok(())
}

fn code_block(excerpt: &str) -> String {
    let fence = backtick_fence(excerpt, 3);
    format!("{fence}\n{excerpt}\n{fence}")
}

fn backtick_fence(text: &str, minimum: usize) -> String {
    let longest_run = text.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(minimum.max(longest_run + 1))
}

fn gh(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("gh")
        .args(args)
        .current_dir(root)
        .output()
        .context("run GitHub CLI (gh)")?;
    ensure!(
        output.status.success(),
        "gh failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    String::from_utf8(output.stdout).context("gh output was not UTF-8")
}

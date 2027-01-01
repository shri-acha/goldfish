use std::path::Path;

use anyhow::{Context, Result, ensure};
use goldfish::policy::{ChangeKind, Policy, Release, ReleaseDate};
use toml_edit::{DocumentMut, Item, value};

use crate::{marker, release, repository};

#[derive(clap::Args)]
pub struct Retire {
    /// ID of the registered compatibility change
    id: String,
    /// Release in which the fallback is removed
    #[arg(long)]
    target: Release,
    /// Evaluation date for an unscheduled target (YYYY-MM-DD)
    #[arg(long)]
    as_of: Option<ReleaseDate>,
    /// HTTPS sign-off link for an external consumer, if not already recorded
    #[arg(long)]
    evidence: Option<String>,
    /// Delete checksum-verified blocks and their markers before recording retirement
    #[arg(long)]
    remove: bool,
    /// Assess retirement and preview edits without writing any files
    #[arg(long)]
    dry_run: bool,
}

impl Retire {
    pub fn run(self, root: &Path) -> Result<()> {
        let id = &self.id;
        let evidence = &self.evidence;
        let mut target = self.target;
        let mut assess = |text: String,
                          edits: &mut Vec<repository::SourceEdit>|
         -> Result<Option<String>> {
            let mut policy = Policy::parse(&text)?;
            target = policy.release_line(&target);
            policy.validate_current_target(&target)?;
            let date_is_new = !policy.release_dates.contains_key(&target);
            let date_to_record = policy
                .set_target_date(&target, self.as_of)?
                .filter(|_| date_is_new);
            let (index, change) = policy
                .changes
                .iter()
                .enumerate()
                .find(|(_, change)| &change.id == id)
                .with_context(|| format!("unknown compatibility change: {id}"))?;
            if self.dry_run {
                println!("Retirement assessment: {id} at {target}");
                let sources: Vec<_> = policy
                    .requiring_sources(change, &target)
                    .map(ToString::to_string)
                    .collect();
                if sources.is_empty() {
                    println!("Support window has cleared.");
                } else {
                    println!("Still required by: {}", sources.join(", "));
                }
                if change.kind == ChangeKind::ExternalConsumer {
                    if !sources.is_empty() && !policy.compat.require_external_consumer_window {
                        println!("Sign-off permits early retirement under this policy.");
                    }
                    println!(
                        "Sign-off evidence: {}",
                        evidence
                            .as_ref()
                            .or(change.retirement_evidence.as_ref())
                            .map_or("missing", String::as_str)
                    );
                } else {
                    println!("Upgrade verification required by check; no hooks run.");
                }
            }
            if let Some(retired) = &change.retired {
                ensure!(retired == &target, "{id}: already retired in {retired}");
                ensure!(
                    evidence.is_none() || evidence == &change.retirement_evidence,
                    "{id}: recorded retirement evidence cannot be changed"
                );
                repository::check_retired_marker(id, &repository::scan(root)?)?;
                return Ok(None);
            }

            let mut document = text.parse::<DocumentMut>()?;
            if let Some(date) = date_to_record {
                release::write_date(&mut document, &target, date);
            }
            let entry = document
                .get_mut("change")
                .and_then(|changes| changes.get_mut(index))
                .and_then(Item::as_table_like_mut)
                .with_context(|| format!("could not locate {id} in goldfish.toml"))?;
            entry.insert("retired", value(target.to_string()));
            if let Some(evidence) = evidence
                && change.retirement_evidence.as_ref() != Some(evidence)
            {
                let mut link = toml_edit::Value::from(evidence.as_str());
                if let Some(previous) = entry
                    .get_mut("retirement_evidence")
                    .and_then(Item::as_value_mut)
                {
                    *link.decor_mut() = previous.decor().clone();
                    *previous = link;
                } else {
                    entry.insert("retirement_evidence", Item::Value(link));
                }
            }
            let updated = document.to_string();
            let validation =
                Policy::parse(&updated).with_context(|| format!("retire {id} in {target}"));
            if self.dry_run {
                if let Some(date) = date_to_record {
                    println!("Would record {date} for {target} in [release_dates]");
                }
                println!("Would set retired = \"{target}\"");
                if let Some(link) = evidence {
                    println!(
                        "Would set retirement_evidence = {}",
                        toml_edit::Value::from(link.as_str())
                    );
                }
            }
            if self.dry_run
                && let Err(error) = &validation
                && let Some(markers) = repository::scan(root)?.get(id)
            {
                let locations = markers
                    .iter()
                    .map(|m| m.location.as_str())
                    .collect::<Vec<_>>();
                anyhow::bail!(
                    "{error:#}\n{id}: markers remain at {}",
                    locations.join(", ")
                );
            }
            validation?;
            let markers = repository::scan(root)?;
            if self.remove {
                let blocks = markers.get(id).with_context(|| format!("{id}: no counted markers found; omit --remove if the fallback was removed manually"))?;
                *edits = marker::plan_removal(root, id, blocks, self.dry_run)?;
            } else {
                repository::check_retired_marker(id, &markers)?;
            }
            Ok(Some(updated))
        };
        if self.dry_run {
            let text = std::fs::read_to_string(root.join(repository::CONFIG))
                .context("read goldfish.toml")?;
            if assess(text, &mut Vec::new())?.is_some() {
                println!("Ready to record retirement. No files changed.");
            } else {
                println!("{id} already retired in {target}. No files changed.");
            }
            return Ok(());
        }
        let updated = repository::edit_policy_and_sources(root, assess)?;
        if updated {
            println!("Recorded retirement of {id} in {target} in goldfish.toml");
        } else {
            println!("Retirement of {id} in {target} is already recorded in goldfish.toml");
        }
        println!("Run goldfish check --target {target} to check the retirement.");
        Ok(())
    }
}

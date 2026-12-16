use std::path::Path;

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Policy, Release};
use toml_edit::{DocumentMut, Item, value};

use crate::repository;

#[derive(clap::Args)]
pub struct Retire {
    /// ID of the registered compatibility change
    id: String,
    /// Release in which the fallback is removed
    #[arg(long)]
    target: Release,
    /// HTTPS sign-off link for an external consumer, if not already recorded
    #[arg(long)]
    evidence: Option<String>,
}

impl Retire {
    pub fn run(self, root: &Path) -> Result<()> {
        let Self {
            id,
            mut target,
            evidence,
        } = self;
        let updated = repository::edit_policy(root, |text| {
            let policy = Policy::parse(&text)?;
            target = policy.release_line(&target);
            policy.validate_current_target(&target)?;
            let (index, change) = policy
                .changes
                .iter()
                .enumerate()
                .find(|(_, change)| change.id == id)
                .with_context(|| format!("unknown compatibility change: {id}"))?;
            if let Some(retired) = &change.retired {
                ensure!(retired == &target, "{id}: already retired in {retired}");
                ensure!(
                    evidence.is_none() || evidence == change.retirement_evidence,
                    "{id}: recorded retirement evidence cannot be changed"
                );
                repository::check_retired_marker(&id, &repository::scan(root)?)?;
                return Ok(None);
            }

            let mut document = text.parse::<DocumentMut>()?;
            let entry = document
                .get_mut("change")
                .and_then(|changes| changes.get_mut(index))
                .and_then(Item::as_table_like_mut)
                .with_context(|| format!("could not locate {id} in goldfish.toml"))?;
            entry.insert("retired", value(target.to_string()));
            if let Some(evidence) = &evidence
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
            Policy::parse(&updated).with_context(|| format!("retire {id} in {target}"))?;
            repository::check_retired_marker(&id, &repository::scan(root)?)?;
            Ok(Some(updated))
        })?;
        if updated {
            println!("Recorded retirement of {id} in {target} in goldfish.toml");
        } else {
            println!("Retirement of {id} in {target} is already recorded in goldfish.toml");
        }
        println!("Run goldfish check --target {target} to check the retirement.");
        Ok(())
    }
}

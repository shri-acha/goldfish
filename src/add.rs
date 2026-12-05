use std::path::Path;

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Change, ChangeKind, Policy, Release};

use crate::repository;

#[derive(clap::Args)]
pub struct Add {
    id: String,
    #[arg(long)]
    kind: ChangeKind,
    #[arg(long)]
    introduced: Release,
    #[arg(long)]
    last_legacy_writer: Release,
    #[arg(long)]
    reason: String,
    /// Override the default release window for this change
    #[arg(long)]
    window: Option<usize>,
    /// Application migration ID for persisted data
    #[arg(long)]
    migration: Option<String>,
}

impl Add {
    pub fn run(self, root: &Path) -> Result<()> {
        let change = Change {
            id: self.id,
            introduced: self.introduced,
            kind: self.kind,
            last_legacy_writer: self.last_legacy_writer,
            reason: self.reason,
            window: self.window,
            migration: self.migration,
            retired: None,
            retirement_evidence: None,
        };
        repository::edit_policy(root, |mut text| {
            text.push_str("\n[[change]]\n");
            text.push_str(&toml::to_string(&change)?);
            let policy = Policy::parse(&text).with_context(|| match change.kind {
                ChangeKind::PersistedData => format!("register {}: for eager migrations supply --migration and configure real verification.prepare, upgrade, snapshot, legacy_present.{} and assertions.{} commands", change.id, change.id, change.id),
                ChangeKind::ExternalConsumer => format!("register {}", change.id),
            })?;
            ensure!(
                policy
                    .releases
                    .last()
                    .is_none_or(|last| &change.introduced >= last),
                "introduction predates the latest published release"
            );
            Ok(Some(text))
        })?;
        println!(
            "Registered {}. Place this marker in a comment above the fallback:\ngoldfish:compat {}",
            change.id, change.id
        );
        Ok(())
    }
}

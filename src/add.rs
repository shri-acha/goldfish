use std::path::Path;

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Change, ChangeKind, Policy, Release};

use crate::{marker, repository};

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
    /// Insert the marker above PATH:LINE (repository-relative path, 1-based line)
    #[arg(long, value_name = "PATH:LINE")]
    at: Option<String>,
    /// Override the source comment prefix (#, //, or --)
    #[arg(long, requires = "at", value_parser = ["#", "//", "--"], allow_hyphen_values = true)]
    comment_prefix: Option<String>,
    /// Preview the declaration and marker without writing either
    #[arg(long, requires = "at")]
    dry_run: bool,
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
        let mut placement = None;
        repository::edit_policy(root, |mut text| {
            let declaration = toml::to_string(&change)?;
            text.push_str("\n[[change]]\n");
            text.push_str(&declaration);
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
            if let Some(at) = self.at.as_deref() {
                let marker =
                    marker::Placement::plan(root, at, self.comment_prefix.as_deref(), &change.id)?;
                if self.dry_run {
                    println!("Would append to goldfish.toml:\n[[change]]\n{declaration}");
                    marker.preview();
                    return Ok(None);
                }
                placement = Some((at, marker.stage(root)?));
            }
            Ok(Some(text))
        })?;
        if self.dry_run {
            return Ok(());
        }
        if let Some((at, placement)) = placement {
            placement.apply(root).with_context(|| format!(
                "registered {} in goldfish.toml, but could not place the marker; add goldfish:compat {} in a comment above the fallback at {}",
                change.id, change.id, at
            ))?;
            println!("Registered {} and marked the fallback at {}", change.id, at);
            return Ok(());
        }
        println!(
            "Registered {}. Place this marker in a comment above the fallback:\ngoldfish:compat {}",
            change.id, change.id
        );
        Ok(())
    }
}

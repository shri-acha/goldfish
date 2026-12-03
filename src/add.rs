use std::{fs, io::Write, path::Path};

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Change, ChangeKind, Policy, Release};

use crate::repository::CONFIG;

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
        let path = root.join(CONFIG);
        // The fixed-name temp file serializes registrations and is renamed on success.
        let mut pending = tempfile::Builder::new()
            .prefix("goldfish.toml.lock")
            .rand_bytes(0)
            .tempfile_in(root)
            .context("create goldfish.toml.lock (another registration may be in progress)")?;
        let metadata = fs::symlink_metadata(&path).context("read goldfish.toml metadata")?;
        ensure!(metadata.is_file(), "goldfish.toml must be a regular file");
        let mut text = fs::read_to_string(&path)?;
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
        pending.write_all(text.as_bytes())?;
        pending.as_file().set_permissions(metadata.permissions())?;
        pending.persist(path)?;
        println!(
            "Registered {}. Place this marker in a comment above the fallback:\ngoldfish:compat {}",
            change.id, change.id
        );
        Ok(())
    }
}

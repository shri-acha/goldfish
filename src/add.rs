use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Change, ChangeKind, MetricWindow, Policy, Release};
use toml_edit::{Array, Document, DocumentMut, Item, Value};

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
    /// Override the default window with a number of calendar days
    #[arg(long, conflicts_with = "window")]
    window_days: Option<u32>,
    /// Name of the metric measuring the legacy consumer cohort
    #[arg(long, requires = "metric_max", conflicts_with_all = ["window", "window_days"])]
    window_metric: Option<String>,
    /// Maximum metric value (inclusive) at which the window clears
    #[arg(long, requires = "window_metric")]
    metric_max: Option<u64>,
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
        let mut placement = None;
        repository::edit_policy(root, |mut text| {
            // Verification hooks may already refer to the change being added.
            let policy: Policy = toml::from_str(&text).context("invalid Goldfish policy")?;
            let change = Change {
                id: self.id.clone(),
                introduced: policy.release_line(&self.introduced),
                kind: self.kind,
                last_legacy_writer: policy.release_line(&self.last_legacy_writer),
                reason: self.reason,
                window: self.window,
                window_days: self.window_days,
                window_metric: self
                    .window_metric
                    .zip(self.metric_max)
                    .map(|(name, max)| MetricWindow { name, max }),
                metric_observations: BTreeMap::new(),
                migration: self.migration,
                retired: None,
                retirement_evidence: None,
            };
            let declaration = toml::to_string(&change)?;
            let document = Document::parse(text.as_str())?;
            let preview = if let Some(changes) = document.get("change").and_then(Item::as_array) {
                let entry = Value::InlineTable(
                    declaration
                        .parse::<DocumentMut>()?
                        .into_table()
                        .into_inline_table(),
                );
                let entry = entry.to_string();
                for (offset, insertion) in inline_insertions(&text, changes, &entry)? {
                    text.insert_str(offset, &insertion);
                }
                format!("Would append to the change array in goldfish.toml:\n{entry}")
            } else {
                text.push_str("\n[[change]]\n");
                // A metric table in an array-of-tables declaration belongs to the last change.
                text.push_str(
                    &declaration.replace("\n[window_metric]\n", "\n[change.window_metric]\n"),
                );
                format!("Would append to goldfish.toml:\n[[change]]\n{declaration}")
            };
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
                    println!("{preview}");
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
                self.id, self.id, at
            ))?;
            println!("Registered {} and marked the fallback at {}", self.id, at);
            return Ok(());
        }
        println!(
            "Registered {}. Place this marker in a comment above the fallback:\ngoldfish:compat {}",
            self.id, self.id
        );
        Ok(())
    }
}

fn inline_insertions(text: &str, changes: &Array, entry: &str) -> Result<Vec<(usize, String)>> {
    // Insert at the parsed spans to retain the rest of the document byte for byte.
    let array = changes.span().context("missing change array span")?;
    let last = changes.iter().last().and_then(Value::span);
    let close = array.end - 1;
    let after_last = last.as_ref().map_or(array.start + 1, |span| span.end);
    if let Some((before_close, closing_indent)) = text[after_last..close].rsplit_once('\n')
        && closing_indent.trim().is_empty()
    {
        let newline = if before_close.ends_with('\r') {
            "\r\n"
        } else {
            "\n"
        };
        let indent = last
            .as_ref()
            .and_then(|span| text[array.start..span.start].rsplit_once('\n'))
            .map(|(_, indent)| indent)
            .filter(|indent| indent.trim().is_empty());
        let default_indent = format!("{closing_indent}    ");
        let indent = indent.unwrap_or(&default_indent);
        let trailing_comma = if changes.trailing_comma() || last.is_none() {
            ","
        } else {
            ""
        };
        let mut insertions = vec![(
            close - closing_indent.len(),
            format!("{indent}{entry}{trailing_comma}{newline}"),
        )];
        if last.is_some() && !changes.trailing_comma() {
            insertions.push((after_last, ",".into()));
        }
        Ok(insertions)
    } else {
        let separator = if last.is_some() { ", " } else { "" };
        Ok(vec![(after_last, format!("{separator}{entry}"))])
    }
}

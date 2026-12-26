use std::{collections::BTreeSet, str::FromStr};

use anyhow::{Context, Result, ensure};
use goldfish::policy::{Policy, Release};
use toml_edit::{DocumentMut, InlineTable, Item, Value};

use crate::release::write_release_value;

#[derive(Clone)]
pub struct Observation {
    id: String,
    count: i64,
}

impl FromStr for Observation {
    type Err = anyhow::Error;

    fn from_str(input: &str) -> Result<Self> {
        let (id, count) = input.split_once('=').context("expected ID=COUNT")?;
        ensure!(goldfish::policy::valid_id(id), "invalid change ID: {id:?}");
        let count = count
            .parse::<i64>()
            .context("expected a nonnegative TOML integer count")?;
        ensure!(count >= 0, "metric count must be nonnegative");
        Ok(Self {
            id: id.into(),
            count,
        })
    }
}

pub fn apply(
    policy: &Policy,
    text: &str,
    target: &Release,
    observations: &[Observation],
) -> Result<Option<String>> {
    let target = &policy.release_line(target);
    let mut document = text.parse::<DocumentMut>()?;
    let mut seen = BTreeSet::new();
    let mut changed = false;
    for Observation { id, count } in observations {
        ensure!(seen.insert(id), "{id}: supplied more than one metric count");
        let (index, change) = policy
            .changes
            .iter()
            .enumerate()
            .find(|(_, change)| &change.id == id)
            .with_context(|| format!("unknown compatibility change: {id}"))?;
        let metric = policy
            .metric_status(change, target)
            .with_context(|| format!("{id}: no metric window configured"))?;
        if metric.observed == u64::try_from(*count).ok() {
            continue;
        }
        ensure!(
            change.retired.is_none(),
            "{id}: cannot change observations after retirement"
        );

        let entry = document
            .get_mut("change")
            .and_then(|changes| changes.get_mut(index))
            .and_then(Item::as_table_like_mut)
            .with_context(|| format!("could not locate {id} in goldfish.toml"))?;
        if !entry.contains_key("metric_observations") {
            entry.insert(
                "metric_observations",
                Item::Value(Value::InlineTable(InlineTable::new())),
            );
        }
        let observations = entry
            .get_mut("metric_observations")
            .and_then(Item::as_table_like_mut)
            .context("expected a metric_observations table")?;
        write_release_value(observations, target, Value::from(*count));
        changed = true;
    }
    Ok(changed.then(|| document.to_string()))
}

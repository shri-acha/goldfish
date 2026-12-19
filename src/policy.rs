use std::{collections::BTreeMap, fmt, str::FromStr};

use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::{Deserialize, Deserializer};
use serde::{Serialize, Serializer};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Release(Version);

impl Serialize for Release {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl FromStr for Release {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let value = value.strip_prefix('v').unwrap_or(value);
        let version = if !value.contains(['-', '+']) && value.split('.').count() == 2 {
            Version::parse(&format!("{value}.0"))?
        } else {
            Version::parse(value)?
        };
        ensure!(version.pre.is_empty(), "expected a stable release");
        Ok(Self(Version::new(
            version.major,
            version.minor,
            version.patch,
        )))
    }
}

impl Release {
    /// The next release of this unit in the same major line, or `None` on overflow.
    pub fn next(&self, unit: ReleaseUnit) -> Option<Self> {
        let Version {
            major,
            minor,
            patch,
            ..
        } = self.0;
        let (minor, patch) = match unit {
            ReleaseUnit::Minor => (minor.checked_add(1)?, 0),
            ReleaseUnit::Patch => (minor, patch.checked_add(1)?),
        };
        Some(Self(Version::new(major, minor, patch)))
    }
}

impl fmt::Display for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<'de> Deserialize<'de> for Release {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum ReleaseUnit {
    Minor,
    Patch,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UpgradePolicy {
    pub window: usize,
    pub release_unit: ReleaseUnit,
    pub allow_skipped_releases: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CompatPolicy {
    pub require_marker: bool,
    pub require_eager_migration: bool,
    #[serde(default)]
    pub require_external_consumer_window: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, clap::ValueEnum, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeKind {
    PersistedData,
    ExternalConsumer,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub id: String,
    pub kind: ChangeKind,
    pub introduced: Release,
    pub last_legacy_writer: Release,
    pub reason: String,
    pub window: Option<usize>,
    pub migration: Option<String>,
    pub retirement_evidence: Option<String>,
    pub retired: Option<Release>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub prepare: Vec<String>,
    pub upgrade: Vec<String>,
    pub snapshot: Vec<String>,
    #[serde(default)]
    pub assertions: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub legacy_present: BTreeMap<String, Vec<String>>,
    pub rejection: Option<Rejection>,
    #[serde(default)]
    pub routes: Vec<VerificationRoute>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VerificationRoute {
    pub releases: Vec<Release>,
    pub assertion: Vec<String>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rejection {
    pub exit_code: u8,
    pub diagnostic: String,
    pub snapshot: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitHubIssues {
    pub repository: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub releases: Vec<Release>,
    pub upgrade: UpgradePolicy,
    pub compat: CompatPolicy,
    #[serde(default, rename = "change")]
    pub changes: Vec<Change>,
    pub verification: Option<Verification>,
    pub github_issues: Option<GitHubIssues>,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

impl Policy {
    pub fn parse(text: &str) -> Result<Self> {
        let policy: Self = toml::from_str(text).context("invalid Goldfish policy")?;
        policy.validate()?;
        Ok(policy)
    }

    /// Map an input version to the compatibility release tracked by this policy.
    pub fn release_line(&self, release: &Release) -> Release {
        match self.upgrade.release_unit {
            ReleaseUnit::Minor => Release(Version::new(release.0.major, release.0.minor, 0)),
            ReleaseUnit::Patch => release.clone(),
        }
    }

    fn validate_unit(&self, release: &Release) -> Result<()> {
        ensure!(
            self.upgrade.release_unit != ReleaseUnit::Minor || release.0.patch == 0,
            "{release} is not a minor release; use the release-line version"
        );
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        ensure!(self.upgrade.window > 0, "upgrade.window must be positive");
        ensure!(
            self.releases.windows(2).all(|pair| pair[0] < pair[1]),
            "releases must be strictly increasing"
        );
        for release in &self.releases {
            self.validate_unit(release)?;
        }
        let mut ids = BTreeMap::new();
        for change in &self.changes {
            let id = &change.id;
            ensure!(valid_id(id), "invalid change ID: {id:?}");
            ensure!(
                ids.insert(id, change).is_none(),
                "duplicate change ID: {id}"
            );
            ensure!(!change.reason.trim().is_empty(), "{id}: missing reason");
            ensure!(change.window != Some(0), "{id}: window must be positive");
            self.validate_target(&change.introduced)?;
            ensure!(
                self.releases.contains(&change.last_legacy_writer),
                "{id}: last_legacy_writer must be a published release"
            );
            ensure!(
                change.last_legacy_writer < change.introduced,
                "{id}: last_legacy_writer must precede introduced"
            );
            if let Some(retired) = &change.retired {
                self.validate_target(retired)?;
                ensure!(
                    retired > &change.introduced,
                    "{id}: retired must follow introduced"
                );
                if change.kind == ChangeKind::PersistedData
                    || self.compat.require_external_consumer_window
                {
                    ensure!(
                        self.requiring_sources(change, retired).next().is_none(),
                        "{id}: cannot retire in {retired}; a supported source still needs the compatibility code"
                    );
                }
                if change.kind == ChangeKind::ExternalConsumer {
                    ensure!(
                        change
                            .retirement_evidence
                            .as_deref()
                            .is_some_and(|evidence| {
                                evidence.strip_prefix("https://").is_some_and(|link| {
                                    !link.is_empty() && !link.contains(char::is_whitespace)
                                })
                            }),
                        "{id}: external-consumer retirement requires a retirement_evidence HTTPS link"
                    );
                }
            }
            if change.kind == ChangeKind::PersistedData
                && (self.compat.require_eager_migration || change.retired.is_some())
            {
                ensure!(
                    change
                        .migration
                        .as_ref()
                        .is_some_and(|value| !value.trim().is_empty()),
                    "{id}: an eager migration ID is required"
                );
                let previously_retired = change
                    .retired
                    .as_ref()
                    .zip(self.releases.last())
                    .is_some_and(|(retired, latest)| retired < latest);
                ensure!(
                    previously_retired
                        || self
                            .verification
                            .as_ref()
                            .is_some_and(|v| v.assertions.contains_key(id)),
                    "{id}: a verification assertion is required"
                );
                ensure!(
                    previously_retired
                        || self
                            .verification
                            .as_ref()
                            .is_some_and(|v| v.legacy_present.contains_key(id)),
                    "{id}: a legacy_present assertion is required"
                );
            }
        }
        if let Some(v) = &self.verification {
            for route in &v.routes {
                ensure!(
                    route.releases.len() >= 3,
                    "verification route needs a source, intermediate and target"
                );
                for pair in route.releases.windows(2) {
                    self.validate_target(&pair[1])?;
                    ensure!(
                        self.verification_sources(&pair[1]).any(|r| r == &pair[0]),
                        "unsupported verification route hop {} -> {}",
                        pair[0],
                        pair[1]
                    );
                }
            }
            if let Some(rejection) = &v.rejection {
                ensure!(
                    (1..=125).contains(&rejection.exit_code),
                    "verification.rejection.exit_code must be between 1 and 125"
                );
                ensure!(
                    !rejection.diagnostic.trim().is_empty()
                        && !rejection.diagnostic.contains(['\r', '\n']),
                    "verification.rejection.diagnostic must be a nonempty stderr line"
                );
            }
            for (name, command) in [
                ("prepare", &v.prepare),
                ("upgrade", &v.upgrade),
                ("snapshot", &v.snapshot),
            ]
            .into_iter()
            .chain(
                v.routes
                    .iter()
                    .map(|route| ("route assertion", &route.assertion)),
            )
            .chain(
                v.rejection
                    .iter()
                    .map(|rejection| ("rejection.snapshot", &rejection.snapshot)),
            )
            .chain(
                v.assertions
                    .iter()
                    .chain(&v.legacy_present)
                    .map(|(id, command)| (id.as_str(), command)),
            ) {
                ensure!(
                    command
                        .first()
                        .is_some_and(|program| !program.trim().is_empty()),
                    "{name}: verification command is empty"
                );
            }
            for id in v.assertions.keys().chain(v.legacy_present.keys()) {
                ensure!(
                    ids.contains_key(id),
                    "verification assertion for unknown change: {id}"
                );
            }
        }
        Ok(())
    }

    pub fn validate_target(&self, target: &Release) -> Result<()> {
        self.validate_unit(target)?;
        ensure!(
            self.releases.contains(target) || self.releases.last().is_none_or(|last| target > last),
            "{target} must be a published release or newer than the release history"
        );
        Ok(())
    }

    pub fn validate_current_target(&self, target: &Release) -> Result<()> {
        self.validate_target(target)?;
        ensure!(
            self.releases.last().is_none_or(|last| target >= last),
            "{target} predates the latest published release; use the checkout for that release"
        );
        Ok(())
    }

    pub fn window_for(&self, change: &Change) -> usize {
        change.window.unwrap_or(self.upgrade.window)
    }

    fn sources_in_window<'a>(
        &'a self,
        target: &'a Release,
        window: usize,
    ) -> impl Iterator<Item = &'a Release> {
        let count = if self.upgrade.allow_skipped_releases {
            window
        } else {
            1
        };
        let bridge = target.0.major.checked_sub(1).and_then(|major| {
            self.releases
                .iter()
                .rev()
                .find(|release| release.0.major == major)
        });
        self.releases
            .iter()
            .rev()
            .filter(move |release| {
                (release.0.major == target.0.major && *release < target) || Some(*release) == bridge
            })
            .take(count)
    }

    pub fn sources<'a>(&'a self, target: &'a Release) -> impl Iterator<Item = &'a Release> {
        self.sources_in_window(target, self.upgrade.window)
    }

    pub fn verification_sources<'a>(
        &'a self,
        target: &'a Release,
    ) -> impl Iterator<Item = &'a Release> {
        let extra_window = self
            .extended_windows(target)
            .filter_map(|change| change.window)
            .max()
            .unwrap_or(0);
        // All windows count back from the same target, so the widest covers their union.
        self.sources_in_window(target, self.upgrade.window.max(extra_window))
    }

    fn extended_windows<'a>(&'a self, target: &'a Release) -> impl Iterator<Item = &'a Change> {
        self.active_changes(target).filter(|change| {
            change.kind == ChangeKind::PersistedData
                && self.window_for(change) > self.upgrade.window
                && change
                    .retired
                    .as_ref()
                    .is_none_or(|retired| retired >= target)
        })
    }

    pub fn verification_reasons(&self, source: &Release, target: &Release) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.sources(target).any(|release| release == source) {
            reasons.push(format!("default window ({})", self.upgrade.window));
        } else {
            for change in self.extended_windows(target) {
                let window = self.window_for(change);
                if self
                    .sources_in_window(target, window)
                    .any(|release| release == source)
                {
                    reasons.push(format!("persisted-data window ({window}): {}", change.id));
                }
            }
        }
        if source.0.major < target.0.major {
            reasons.push("previous-major bridge".into());
        }
        reasons
    }

    pub fn change_sources<'a>(
        &'a self,
        change: &'a Change,
        target: &'a Release,
    ) -> impl Iterator<Item = &'a Release> {
        self.sources_in_window(target, self.window_for(change))
    }

    pub fn requiring_sources<'a>(
        &'a self,
        change: &'a Change,
        target: &'a Release,
    ) -> impl Iterator<Item = &'a Release> {
        self.change_sources(change, target)
            .filter(move |source| *source <= &change.last_legacy_writer)
    }

    pub fn active_changes<'a>(&'a self, target: &'a Release) -> impl Iterator<Item = &'a Change> {
        self.changes
            .iter()
            .filter(move |change| &change.introduced <= target)
    }

    pub fn due_for_review(&self, change: &Change, target: &Release) -> bool {
        &change.introduced <= target
            && change.retired.is_none()
            && self.requiring_sources(change, target).next().is_none()
    }

    /// Whether an introduced change that is not retired by `target` still has a requiring source.
    pub fn still_required(&self, change: &Change, target: &Release) -> bool {
        &change.introduced <= target
            && change
                .retired
                .as_ref()
                .is_none_or(|retired| retired > target)
            && self.requiring_sources(change, target).next().is_some()
    }

    pub fn data_changes<'a>(&'a self, target: &'a Release) -> impl Iterator<Item = &'a Change> {
        self.active_changes(target).filter(move |change| {
            change.kind == ChangeKind::PersistedData
                && change
                    .retired
                    .as_ref()
                    .is_none_or(|retired| retired >= target)
                && (self.compat.require_eager_migration
                    || &change.introduced == target
                    || change.retired.as_ref() == Some(target))
        })
    }
}

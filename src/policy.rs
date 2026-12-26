use std::{
    collections::{BTreeMap, btree_map::Entry},
    fmt,
    str::FromStr,
};

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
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

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ReleaseDate(NaiveDate);

impl FromStr for ReleaseDate {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").context("expected YYYY-MM-DD")?;
        ensure!(
            value.len() == 10 && !value.starts_with("0000") && date.to_string() == value,
            "expected YYYY-MM-DD with a year from 0001 to 9999"
        );
        Ok(Self(date))
    }
}

impl fmt::Display for ReleaseDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl ReleaseDate {
    pub fn today() -> Self {
        Self(chrono::Utc::now().date_naive())
    }

    pub fn days_since(self, earlier: Self) -> i64 {
        (self.0 - earlier.0).num_days()
    }

    pub fn checked_add_days(self, days: u32) -> Option<Self> {
        let date = self
            .0
            .checked_add_days(chrono::Days::new(u64::from(days)))?;
        (date <= NaiveDate::from_ymd_opt(9999, 12, 31)?).then_some(Self(date))
    }
}

impl<'de> Deserialize<'de> for ReleaseDate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl Serialize for ReleaseDate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Window<'a> {
    Releases(usize),
    Days(u32),
    Metric(&'a MetricWindow),
}

impl Window<'_> {
    pub fn fields(self) -> (Option<usize>, Option<u32>) {
        match self {
            Self::Releases(count) => (Some(count), None),
            Self::Days(days) => (None, Some(days)),
            Self::Metric(_) => (None, None),
        }
    }

    fn includes(self, index: usize, age: Option<i64>) -> bool {
        match self {
            Self::Releases(count) => index < count,
            // An undated target must never make a source expire. Commands and policy
            // validation require a date before making decisions about such a target.
            Self::Days(days) => age.is_none_or(|age| age <= i64::from(days)),
            // Metric windows describe a legacy consumer cohort, not upgrade paths.
            Self::Metric(_) => false,
        }
    }
}

impl fmt::Display for Window<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Releases(count) => write!(f, "{count}"),
            Self::Days(days) => write!(f, "{days} days"),
            Self::Metric(metric) => write!(f, "{} <= {}", metric.name, metric.max),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MetricWindow {
    pub name: String,
    pub max: u64,
}

#[derive(Clone, Copy, Serialize)]
pub struct MetricStatus<'a> {
    #[serde(flatten)]
    pub window: &'a MetricWindow,
    pub observed: Option<u64>,
}

impl MetricStatus<'_> {
    pub fn is_clear(self) -> bool {
        self.observed.is_some_and(|count| count <= self.window.max)
    }
}

impl fmt::Display for MetricStatus<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(count) = self.observed {
            write!(
                f,
                "{}: {count} (maximum {})",
                self.window.name, self.window.max
            )
        } else {
            write!(
                f,
                "{}: no observation for this target (maximum {})",
                self.window.name, self.window.max
            )
        }
    }
}

#[derive(Serialize)]
pub struct WindowTiming {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<ReleaseDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_legacy_writer_date: Option<ReleaseDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_through: Option<ReleaseDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_eligible_on: Option<ReleaseDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days_remaining: Option<i64>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UpgradePolicy {
    pub window: Option<usize>,
    pub window_days: Option<u32>,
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
    /// How `goldfish check` treats unretired fallbacks that are due for removal review.
    #[serde(default)]
    pub on_due: DuePolicy,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum DuePolicy {
    /// Fail the check until every due fallback is removed and retired.
    #[default]
    Fail,
    /// Report due fallbacks as warnings and let the check pass.
    Warn,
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
    pub window_days: Option<u32>,
    pub window_metric: Option<MetricWindow>,
    #[serde(
        default,
        deserialize_with = "release_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub metric_observations: BTreeMap<Release, u64>,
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
    #[serde(default, deserialize_with = "release_map")]
    pub release_dates: BTreeMap<Release, ReleaseDate>,
    pub upgrade: UpgradePolicy,
    pub compat: CompatPolicy,
    #[serde(default, rename = "change")]
    pub changes: Vec<Change>,
    pub verification: Option<Verification>,
    pub github_issues: Option<GitHubIssues>,
}

fn release_map<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
    deserializer: D,
) -> Result<BTreeMap<Release, V>, D::Error> {
    let mut entries = BTreeMap::new();
    for (version, value) in BTreeMap::<String, V>::deserialize(deserializer)? {
        let release: Release = version.parse().map_err(serde::de::Error::custom)?;
        match entries.entry(release) {
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
            Entry::Occupied(entry) => {
                return Err(serde::de::Error::custom(format!(
                    "duplicate entry for release {}",
                    entry.key()
                )));
            }
        }
    }
    Ok(entries)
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
        ensure!(
            self.upgrade.window.is_some() != self.upgrade.window_days.is_some(),
            "[upgrade] must set exactly one of window or window_days"
        );
        ensure!(
            self.upgrade.window != Some(0),
            "upgrade.window must be positive"
        );
        ensure!(
            self.upgrade.window_days != Some(0),
            "upgrade.window_days must be positive"
        );
        ensure!(
            self.releases.windows(2).all(|pair| pair[0] < pair[1]),
            "releases must be strictly increasing"
        );
        let timed = self.uses_time_windows();
        for release in &self.releases {
            self.validate_unit(release)?;
            if timed {
                self.require_date(release)?;
            }
        }
        for release in self.release_dates.keys() {
            self.validate_target(release)?;
        }
        ensure!(
            self.release_dates.values().is_sorted(),
            "release_dates must be nondecreasing in release order"
        );
        let mut ids = BTreeMap::new();
        for change in &self.changes {
            let id = &change.id;
            ensure!(valid_id(id), "invalid change ID: {id:?}");
            ensure!(
                ids.insert(id, change).is_none(),
                "duplicate change ID: {id}"
            );
            ensure!(!change.reason.trim().is_empty(), "{id}: missing reason");
            ensure!(
                [
                    change.window.is_some(),
                    change.window_days.is_some(),
                    change.window_metric.is_some()
                ]
                .into_iter()
                .filter(|set| *set)
                .count()
                    <= 1,
                "{id}: set at most one of window, window_days, or window_metric"
            );
            ensure!(change.window != Some(0), "{id}: window must be positive");
            ensure!(
                change.window_days != Some(0),
                "{id}: window_days must be positive"
            );
            self.validate_target(&change.introduced)?;
            if let Some(metric) = &change.window_metric {
                ensure!(
                    change.kind == ChangeKind::ExternalConsumer,
                    "{id}: window_metric is only supported for external-consumer changes"
                );
                ensure!(
                    !metric.name.trim().is_empty(),
                    "{id}: window_metric.name must not be empty"
                );
            } else {
                ensure!(
                    change.metric_observations.is_empty(),
                    "{id}: metric_observations requires window_metric"
                );
            }
            for release in change.metric_observations.keys() {
                // A planned target with an observation may be skipped at publication.
                self.validate_unit(release)?;
                ensure!(
                    release >= &change.introduced,
                    "{id}: metric observation for {release} predates introduction"
                );
            }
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
                if timed {
                    self.require_date(retired)?;
                }
                ensure!(
                    retired > &change.introduced,
                    "{id}: retired must follow introduced"
                );
                if let Some(metric) = self.metric_status(change, retired) {
                    ensure!(
                        metric.is_clear(),
                        "{id}: cannot retire in {retired}; metric window has not cleared ({metric})"
                    );
                } else if change.kind == ChangeKind::PersistedData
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
                    if timed {
                        self.require_date(&pair[1])?;
                    }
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

    pub fn uses_time_windows(&self) -> bool {
        self.upgrade.window_days.is_some()
            || self
                .changes
                .iter()
                .any(|change| change.window_days.is_some())
    }

    fn require_date(&self, target: &Release) -> Result<()> {
        ensure!(
            self.release_dates.contains_key(target),
            "{target}: a time window requires a date in [release_dates]"
        );
        Ok(())
    }

    /// Resolve a release evaluation date. Only dates for unpublished, unscheduled
    /// releases may be supplied by the caller or default to today.
    pub fn date_for_target(
        &self,
        target: &Release,
        as_of: Option<ReleaseDate>,
    ) -> Result<Option<ReleaseDate>> {
        if !self.uses_time_windows() {
            return Ok(None);
        }
        if let Some(&recorded) = self.release_dates.get(target) {
            ensure!(
                as_of.is_none_or(|date| date == recorded),
                "{target}: --as-of must match the date recorded in [release_dates] ({recorded})"
            );
            return Ok(Some(recorded));
        }
        let date = as_of.unwrap_or_else(ReleaseDate::today);
        if let Some((release, earliest)) = self.release_dates.range(..target.clone()).next_back() {
            ensure!(
                date >= *earliest,
                "{target}: evaluation date {date} predates {release} ({earliest})"
            );
        }
        if let Some((release, latest)) = self.release_dates.range(target.clone()..).next() {
            ensure!(
                date <= *latest,
                "{target}: evaluation date {date} follows {release} ({latest})"
            );
        }
        Ok(Some(date))
    }

    pub fn set_target_date(
        &mut self,
        target: &Release,
        as_of: Option<ReleaseDate>,
    ) -> Result<Option<ReleaseDate>> {
        let date = self.date_for_target(target, as_of)?;
        if let Some(date) = date {
            self.release_dates.insert(target.clone(), date);
        }
        Ok(date)
    }

    pub fn review_date(
        &self,
        latest: &Release,
        as_of: Option<ReleaseDate>,
    ) -> Result<Option<ReleaseDate>> {
        if !self.uses_time_windows() {
            return Ok(None);
        }
        let date = as_of.unwrap_or_else(ReleaseDate::today);
        let published = self.release_dates.get(latest).with_context(|| {
            format!("{latest}: a time window requires a date in [release_dates]")
        })?;
        ensure!(
            date >= *published,
            "review date {date} predates {latest} ({published})"
        );
        Ok(Some(date))
    }

    fn default_window(&self) -> Window<'static> {
        self.upgrade.window_days.map_or_else(
            || Window::Releases(self.upgrade.window.expect("validated upgrade window")),
            Window::Days,
        )
    }

    pub fn window_for<'a>(&self, change: &'a Change) -> Window<'a> {
        if let Some(metric) = &change.window_metric {
            Window::Metric(metric)
        } else if let Some(days) = change.window_days {
            Window::Days(days)
        } else if let Some(count) = change.window {
            Window::Releases(count)
        } else {
            self.default_window()
        }
    }

    pub fn metric_status<'a>(
        &self,
        change: &'a Change,
        target: &Release,
    ) -> Option<MetricStatus<'a>> {
        Some(MetricStatus {
            window: change.window_metric.as_ref()?,
            observed: change.metric_observations.get(target).copied(),
        })
    }

    pub fn window_cleared_on(
        &self,
        change: &Change,
        target: &Release,
        date: Option<ReleaseDate>,
    ) -> bool {
        if let Some(metric) = self.metric_status(change, target) {
            metric.is_clear()
        } else {
            self.change_sources_on(change, target, date)
                .all(|source| source > &change.last_legacy_writer)
        }
    }

    fn source_candidates<'a>(
        &'a self,
        target: &'a Release,
        date: Option<ReleaseDate>,
    ) -> impl Iterator<Item = (&'a Release, usize, Option<i64>)> {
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
            .take(if self.upgrade.allow_skipped_releases {
                usize::MAX
            } else {
                1
            })
            .enumerate()
            .map(move |(index, source)| {
                let age = date
                    .zip(self.release_dates.get(source))
                    .map(|(target, source)| target.days_since(*source));
                (source, index, age)
            })
    }

    fn sources_in_window<'a>(
        &'a self,
        target: &'a Release,
        window: Window<'a>,
    ) -> impl Iterator<Item = &'a Release> {
        self.sources_in_window_on(target, window, self.release_dates.get(target).copied())
    }

    fn sources_in_window_on<'a>(
        &'a self,
        target: &'a Release,
        window: Window<'a>,
        date: Option<ReleaseDate>,
    ) -> impl Iterator<Item = &'a Release> {
        self.source_candidates(target, date)
            .take_while(move |&(_, index, age)| window.includes(index, age))
            .map(|(release, _, _)| release)
    }

    pub fn sources<'a>(&'a self, target: &'a Release) -> impl Iterator<Item = &'a Release> {
        self.sources_in_window(target, self.default_window())
    }

    pub fn sources_on<'a>(
        &'a self,
        target: &'a Release,
        date: Option<ReleaseDate>,
    ) -> impl Iterator<Item = &'a Release> {
        self.sources_in_window_on(target, self.default_window(), date)
    }

    pub fn verification_sources<'a>(
        &'a self,
        target: &'a Release,
    ) -> impl Iterator<Item = &'a Release> {
        self.verification_sources_on(target, self.release_dates.get(target).copied())
    }

    pub fn verification_sources_on<'a>(
        &'a self,
        target: &'a Release,
        date: Option<ReleaseDate>,
    ) -> impl Iterator<Item = &'a Release> {
        let default = self.default_window();
        let overrides: Vec<_> = self
            .override_windows(target)
            .map(|c| self.window_for(c))
            .collect();
        // Each window covers a prefix of the same newest-first candidates.
        self.source_candidates(target, date)
            .take_while(move |&(_, index, age)| {
                default.includes(index, age) || overrides.iter().any(|w| w.includes(index, age))
            })
            .map(|(release, _, _)| release)
    }

    fn override_windows<'a>(&'a self, target: &'a Release) -> impl Iterator<Item = &'a Change> {
        self.active_changes(target).filter(|change| {
            change.kind == ChangeKind::PersistedData
                && self.window_for(change) != self.default_window()
                && change
                    .retired
                    .as_ref()
                    .is_none_or(|retired| retired >= target)
        })
    }

    pub fn verification_reasons(
        &self,
        source: &Release,
        target: &Release,
        date: Option<ReleaseDate>,
    ) -> Vec<String> {
        let mut reasons = Vec::new();
        if self
            .sources_on(target, date)
            .any(|release| release == source)
        {
            reasons.push(format!("default window ({})", self.default_window()));
        } else {
            for change in self.override_windows(target) {
                let window = self.window_for(change);
                if self
                    .sources_in_window_on(target, window, date)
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

    pub fn change_sources_on<'a>(
        &'a self,
        change: &'a Change,
        target: &'a Release,
        date: Option<ReleaseDate>,
    ) -> impl Iterator<Item = &'a Release> {
        self.sources_in_window_on(target, self.window_for(change), date)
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
        self.due_for_review_on(change, target, self.release_dates.get(target).copied())
    }

    pub fn due_for_review_on(
        &self,
        change: &Change,
        target: &Release,
        date: Option<ReleaseDate>,
    ) -> bool {
        &change.introduced <= target
            && change.retired.is_none()
            && self.window_cleared_on(change, target, date)
    }

    /// Unretired changes due for removal review at `target` on `date`, in declaration order.
    pub fn due_changes<'a>(
        &'a self,
        target: &'a Release,
        date: Option<ReleaseDate>,
    ) -> impl Iterator<Item = &'a Change> {
        self.active_changes(target)
            .filter(move |change| self.due_for_review_on(change, target, date))
    }

    /// Last day any candidate that needs this fallback remains inside its time window.
    pub fn required_through(&self, change: &Change, target: &Release) -> Option<ReleaseDate> {
        let Window::Days(days) = self.window_for(change) else {
            return None;
        };
        let source = self
            .source_candidates(target, None)
            .map(|(source, _, _)| source)
            .find(|source| *source <= &change.last_legacy_writer)?;
        self.release_dates.get(source)?.checked_add_days(days)
    }

    pub fn window_timing(
        &self,
        change: &Change,
        target: &Release,
        date: Option<ReleaseDate>,
    ) -> WindowTiming {
        let timed = matches!(self.window_for(change), Window::Days(_));
        let required_through = if change.retired.is_none() && &change.introduced <= target {
            self.required_through(change, target)
        } else {
            None
        };
        let review_eligible_on = required_through.and_then(|date| date.checked_add_days(1));
        WindowTiming {
            as_of: date,
            last_legacy_writer_date: timed
                .then(|| self.release_dates.get(&change.last_legacy_writer).copied())
                .flatten(),
            required_through,
            review_eligible_on,
            days_remaining: review_eligible_on
                .zip(date)
                .map(|(review, date)| review.days_since(date).max(0)),
        }
    }

    /// Whether an introduced change that is not retired by `target` still has a requiring source.
    pub fn still_required(&self, change: &Change, target: &Release) -> bool {
        &change.introduced <= target
            && change
                .retired
                .as_ref()
                .is_none_or(|retired| retired > target)
            && !self.window_cleared_on(change, target, self.release_dates.get(target).copied())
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

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Cursor, Read, Seek, Write},
    num::NonZeroUsize,
    path::{Component, Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};
use goldfish::policy::{Policy, Release, valid_id};

pub const CONFIG: &str = "goldfish.toml";

pub type Markers = BTreeMap<String, Vec<Marker>>;

pub struct Marker {
    pub location: String,
    pub path: PathBuf,
    pub line: usize,
    pub block: Option<CountedBlock>,
    #[cfg(feature = "github-issues")]
    pub excerpt: String,
}

#[derive(PartialEq, Eq)]
pub struct CountedBlock {
    pub lines: NonZeroUsize,
    pub checksum: String,
}

fn git_path(bytes: &[u8]) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        Ok(PathBuf::from(
            std::str::from_utf8(bytes).context("Git path is not UTF-8")?,
        ))
    }
}

pub fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .context("run git")?;
    ensure!(
        output.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

pub fn load(root: &Path) -> Result<Policy> {
    let path = root.join(CONFIG);
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    Policy::parse(&text)
}

pub fn edit_policy(
    root: &Path,
    edit: impl FnOnce(String) -> Result<Option<String>>,
) -> Result<bool> {
    edit_policy_and_sources(root, |text, _| edit(text))
}

pub struct SourceEdit {
    pub path: PathBuf,
    pub original: String,
    pub updated: String,
}

impl SourceEdit {
    fn stage(&self, root: &Path) -> Result<(tempfile::NamedTempFile, tempfile::NamedTempFile)> {
        let metadata = source_metadata(root, &self.path)?.context("source file is missing")?;
        let path = root.join(&self.path);
        let parent = path
            .parent()
            .context("source file has no parent directory")?;
        let stage = |text: &str| -> Result<_> {
            let mut pending = tempfile::Builder::new()
                .prefix(".goldfish-source-")
                .tempfile_in(parent)?;
            pending.write_all(text.as_bytes())?;
            pending.as_file().set_permissions(metadata.permissions())?;
            Ok(pending)
        };
        Ok((stage(&self.updated)?, stage(&self.original)?))
    }

    fn check(&self, root: &Path, expected: &str) -> Result<()> {
        ensure!(
            source_metadata(root, &self.path)?.is_some()
                && fs::read_to_string(root.join(&self.path))? == expected,
            "{} changed during the edit",
            self.path.display()
        );
        Ok(())
    }
}

pub fn edit_policy_and_sources(
    root: &Path,
    edit: impl FnOnce(String, &mut Vec<SourceEdit>) -> Result<Option<String>>,
) -> Result<bool> {
    let path = root.join(CONFIG);
    // The fixed-name temp file serializes edits and is renamed on success.
    let mut pending = tempfile::Builder::new()
        .prefix("goldfish.toml.lock")
        .rand_bytes(0)
        .tempfile_in(root)
        .context("create goldfish.toml.lock (another policy edit may be in progress)")?;
    let metadata = fs::symlink_metadata(&path).context("read goldfish.toml metadata")?;
    ensure!(metadata.is_file(), "goldfish.toml must be a regular file");
    let original = fs::read_to_string(&path)?;
    let mut sources = Vec::new();
    let updated = edit(original.clone(), &mut sources)?;
    if updated.is_none() && sources.is_empty() {
        return Ok(false);
    }
    if let Some(text) = &updated {
        pending.write_all(text.as_bytes())?;
        pending.as_file().set_permissions(metadata.permissions())?;
    }
    let staged = sources
        .iter()
        .map(|source| {
            source
                .stage(root)
                .with_context(|| format!("stage {}", source.path.display()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut applied = Vec::new();
    let result = (|| -> Result<()> {
        for (source, (replacement, backup)) in sources.iter().zip(staged) {
            source.check(root, &source.original)?;
            replacement
                .persist(root.join(&source.path))
                .with_context(|| format!("replace {}", source.path.display()))?;
            applied.push((source, backup));
        }
        ensure!(
            fs::symlink_metadata(&path)?.is_file() && fs::read_to_string(&path)? == original,
            "goldfish.toml changed during the edit"
        );
        if updated.is_some() {
            pending.persist(path)?;
        }
        Ok(())
    })();
    if let Err(mut error) = result {
        // Keep the original contents available if a concurrent edit prevents rollback.
        for (source, backup) in applied.into_iter().rev() {
            let (backup, restore_error) = match source.check(root, &source.updated) {
                Ok(()) => match backup.persist(root.join(&source.path)) {
                    Ok(_) => continue,
                    Err(failed) => (failed.file, failed.error.into()),
                },
                Err(failed) => (backup, failed),
            };
            error = if let Ok((_, original_path)) = backup.keep() {
                error.context(format!(
                    "could not restore {}: {restore_error:#}; original saved at {}",
                    source.path.display(),
                    original_path.display()
                ))
            } else {
                error.context(format!(
                    "could not restore {}: {restore_error:#}",
                    source.path.display()
                ))
            };
        }
        return Err(error);
    }
    Ok(updated.is_some())
}

pub fn base_commit(root: &Path, base: &str) -> Result<String> {
    let oid = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?;
    Ok(std::str::from_utf8(&oid)?.trim().to_owned())
}

pub fn compare_base(root: &Path, base: &str, policy: &Policy, target: &Release) -> Result<()> {
    let oid = base_commit(root, base)?;
    let previous = git(root, &["show", &format!("{oid}:{CONFIG}")])?;
    // Compare the recorded declarations even if the base predates current validation rules.
    let previous: Policy =
        toml::from_str(std::str::from_utf8(&previous)?).context("invalid base policy")?;
    ensure!(
        policy.releases.starts_with(&previous.releases),
        "published release history must be append-only"
    );
    for (release, date) in &previous.release_dates {
        if previous.releases.contains(release) {
            ensure!(
                policy.release_dates.get(release) == Some(date),
                "{release}: recorded publication date cannot change"
            );
        }
    }
    let retirement = policy.changes.iter().any(|change| {
        change.retired.as_ref() == Some(target)
            && !previous
                .changes
                .iter()
                .any(|old| old.id == change.id && old.retired == change.retired)
    });
    if retirement {
        ensure!(
            policy.upgrade == previous.upgrade && policy.compat == previous.compat,
            "change policy settings separately from a compatibility retirement"
        );
        ensure!(
            policy.releases == previous.releases,
            "record newly published releases separately from a compatibility retirement"
        );
        ensure!(
            previous
                .release_dates
                .iter()
                .all(|(release, date)| policy.release_dates.get(release) == Some(date))
                && policy.release_dates.keys().all(
                    |release| release == target || previous.release_dates.contains_key(release)
                ),
            "change release dates separately from a compatibility retirement"
        );
        ensure!(
            policy.verification == previous.verification,
            "change verification settings separately from a compatibility retirement"
        );
    }
    for old in &previous.changes {
        let current = policy
            .changes
            .iter()
            .find(|change| change.id == old.id)
            .with_context(|| {
                format!(
                    "{}: declaration removed; retain it and record retirement instead",
                    old.id
                )
            })?;
        ensure!(
            old.introduced == current.introduced
                && old.last_legacy_writer <= current.last_legacy_writer
                && old.kind == current.kind,
            "{}: cannot change its kind or introduction, or move the last legacy writer backward",
            old.id
        );
        if retirement {
            ensure!(
                old.window == current.window && old.window_days == current.window_days,
                "{}: change its window separately from a compatibility retirement",
                old.id
            );
            ensure!(
                old.last_legacy_writer == current.last_legacy_writer
                    && old.migration == current.migration,
                "{}: change its last legacy writer or migration separately from retirement",
                old.id
            );
        }
        if old.retired != current.retired {
            ensure!(
                old.retired.is_none() && current.retired.as_ref() == Some(target),
                "{}: newly recorded retirement must match the target, and recorded retirements cannot be changed",
                old.id
            );
        }
        if old.retired.is_some() {
            ensure!(
                old.retirement_evidence == current.retirement_evidence,
                "{}: recorded retirement evidence cannot be changed",
                old.id
            );
            if let Some(release) = &old.retired
                && let Some(date) = previous.release_dates.get(release)
                && !policy.releases.contains(release)
            {
                ensure!(
                    policy.release_dates.get(release) == Some(date),
                    "{release}: recorded retirement date may only change when publishing the release"
                );
            }
        }
    }
    for current in &policy.changes {
        if !previous.changes.iter().any(|old| old.id == current.id) {
            ensure!(
                current.retired.is_none() && &current.introduced == target,
                "{}: a new declaration must be active and introduced in the target release",
                current.id
            );
        }
    }
    Ok(())
}

pub fn source_paths(root: &Path, pathspec: &[&str]) -> Result<Vec<u8>> {
    let mut args = vec![
        "--literal-pathspecs",
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "--deduplicate",
        "-z",
        "--",
    ];
    args.extend_from_slice(pathspec);
    git(root, &args)
}

pub fn source_metadata(root: &Path, relative: &Path) -> Result<Option<fs::Metadata>> {
    if relative == Path::new(CONFIG) {
        return Ok(None);
    }
    // Do not follow symlinked paths, including tracked files replaced by symlinked directories.
    let mut path = root.to_path_buf();
    let mut metadata = None;
    for component in relative.components() {
        let Component::Normal(part) = component else {
            bail!(
                "expected a repository-relative source path: {}",
                relative.display()
            );
        };
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.file_type().is_symlink() => metadata = Some(meta),
            Ok(_) => return Ok(None),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err).with_context(|| format!("inspect {}", path.display())),
        }
    }
    Ok(metadata.filter(fs::Metadata::is_file))
}

pub fn marker_suffix(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let comment = line
        .strip_prefix("//")
        .or_else(|| line.strip_prefix('#'))
        .or_else(|| line.strip_prefix("--"))?;
    comment.trim_start().strip_prefix("goldfish:compat")
}

pub fn parse_marker(suffix: &str) -> Option<(&str, Option<CountedBlock>)> {
    if !suffix.starts_with(char::is_whitespace) {
        return None;
    }
    let mut fields = suffix.split_whitespace();
    let id = fields.next().filter(|id| valid_id(id))?;
    let Some(count) = fields.next() else {
        return Some((id, None));
    };
    let lines = count.strip_prefix("lines=")?.parse().ok()?;
    let checksum = fields.next()?.strip_prefix("sha256=")?;
    if fields.next().is_some()
        || checksum.len() != 64
        || !checksum
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    Some((
        id,
        Some(CountedBlock {
            lines,
            checksum: checksum.into(),
        }),
    ))
}

pub fn scan(root: &Path) -> Result<Markers> {
    let paths = source_paths(root, &[])?;
    let mut markers = Markers::new();
    for bytes in paths
        .split(|&byte| byte == 0)
        .filter(|path| !path.is_empty())
    {
        let relative = git_path(bytes)?;
        if source_metadata(root, &relative)?.is_none() {
            continue;
        }
        let path = root.join(&relative);
        let mut file = File::open(&path).with_context(|| format!("read {}", path.display()))?;
        if let Some(found) =
            scan_file(&mut file, &relative).with_context(|| format!("scan {}", path.display()))?
        {
            for (id, marker) in found {
                markers.entry(id).or_default().push(marker);
            }
        }
    }
    Ok(markers)
}

pub fn scan_commit(root: &Path, oid: &str) -> Result<Markers> {
    // Narrow the blob reads with Git, then apply the same text and marker rules as scan().
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "grep",
            "--no-textconv",
            "-alzF",
            "goldfish:compat",
            oid,
            "--",
        ])
        .output()
        .context("run git grep")?;
    ensure!(
        output.status.success() || output.status.code() == Some(1),
        "git grep: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut markers = Markers::new();
    for spec in output.stdout.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        let path = git_path(
            spec.strip_prefix(format!("{oid}:").as_bytes())
                .context("unexpected git grep path")?,
        )?;
        if path == Path::new(CONFIG) {
            continue;
        }
        let blob = Command::new("git")
            .current_dir(root)
            .args(["cat-file", "blob"])
            .arg(git_path(spec)?)
            .output()?;
        ensure!(blob.status.success(), "read base blob {}", path.display());
        if let Some(found) = scan_file(&mut Cursor::new(blob.stdout), &path)? {
            for (id, marker) in found {
                markers.entry(id).or_default().push(marker);
            }
        }
    }
    Ok(markers)
}

fn scan_file(
    file: &mut (impl Read + Seek),
    relative: &Path,
) -> Result<Option<Vec<(String, Marker)>>> {
    // Validate before assembling lines: a binary file might have no newline at all.
    if !is_source_text(file)? {
        return Ok(None);
    }
    file.rewind()?;
    let mut found: Vec<(String, Marker)> = Vec::new();
    let mut malformed = None;
    #[cfg(feature = "github-issues")]
    let mut excerpts: std::collections::VecDeque<(usize, usize)> = Default::default();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = match line {
            Ok(line) if !line.contains('\0') => line,
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        #[cfg(feature = "github-issues")]
        {
            for &(marker_index, _) in &excerpts {
                let marker = &mut found[marker_index].1;
                marker.excerpt.push('\n');
                marker.excerpt.push_str(&line);
            }
            if excerpts
                .front()
                .is_some_and(|&(_, start)| index - start == 5)
            {
                excerpts.pop_front();
            }
        }
        let Some(suffix) = marker_suffix(&line) else {
            continue;
        };
        let location = format!("{}:{}", relative.display(), index + 1);
        let Some((id, block)) = parse_marker(suffix) else {
            malformed.get_or_insert(location);
            continue;
        };
        #[cfg(feature = "github-issues")]
        excerpts.push_back((found.len(), index));
        found.push((
            id.to_owned(),
            Marker {
                location,
                path: relative.to_owned(),
                line: index + 1,
                block,
                #[cfg(feature = "github-issues")]
                excerpt: line,
            },
        ));
    }
    if let Some(location) = malformed {
        bail!("{location}: expected goldfish:compat <change-id> [lines=N sha256=<checksum>]");
    }
    Ok(Some(found))
}

fn is_source_text(file: &mut impl Read) -> std::io::Result<bool> {
    let mut buffer = [0; 8192];
    let mut carry = 0;
    loop {
        let read = file.read(&mut buffer[carry..])?;
        if read == 0 {
            return Ok(carry == 0);
        }
        let bytes = &buffer[..carry + read];
        if bytes.contains(&0) {
            return Ok(false);
        }
        // A character can straddle two reads; keep its incomplete bytes for the next one.
        let valid = match std::str::from_utf8(bytes) {
            Ok(_) => bytes.len(),
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => return Ok(false),
        };
        carry = bytes.len() - valid;
        buffer.copy_within(valid..valid + carry, 0);
    }
}

pub fn check_retired_marker(id: &str, markers: &Markers) -> Result<()> {
    if let Some(locations) = markers.get(id) {
        bail!(
            "{id}: retired marker still present at {}",
            locations
                .iter()
                .map(|marker| marker.location.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    Ok(())
}

pub fn check(policy: &Policy, markers: &Markers, target: &Release) -> Result<()> {
    for (id, locations) in markers {
        ensure!(
            policy.active_changes(target).any(|change| &change.id == id),
            "{}: marker {id} has no declaration active at {target}",
            locations
                .iter()
                .map(|marker| marker.location.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    for change in policy.active_changes(target) {
        let retired = change
            .retired
            .as_ref()
            .is_some_and(|release| release <= target);
        if retired {
            check_retired_marker(&change.id, markers)?;
        } else if policy.compat.require_marker {
            ensure!(
                markers.contains_key(&change.id),
                "{}: missing marker; retain compatibility or record retirement",
                change.id
            );
        }
    }
    Ok(())
}

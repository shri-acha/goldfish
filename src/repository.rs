use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};
use goldfish::policy::{Policy, Release, valid_id};

pub const CONFIG: &str = "goldfish.toml";

pub type Markers = BTreeMap<String, Vec<Marker>>;

pub struct Marker {
    pub location: String,
    #[cfg(feature = "github-issues")]
    pub excerpt: String,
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
    let path = root.join(CONFIG);
    // The fixed-name temp file serializes edits and is renamed on success.
    let mut pending = tempfile::Builder::new()
        .prefix("goldfish.toml.lock")
        .rand_bytes(0)
        .tempfile_in(root)
        .context("create goldfish.toml.lock (another policy edit may be in progress)")?;
    let metadata = fs::symlink_metadata(&path).context("read goldfish.toml metadata")?;
    ensure!(metadata.is_file(), "goldfish.toml must be a regular file");
    let Some(text) = edit(fs::read_to_string(&path)?)? else {
        return Ok(false);
    };
    pending.write_all(text.as_bytes())?;
    pending.as_file().set_permissions(metadata.permissions())?;
    pending.persist(path)?;
    Ok(true)
}

pub fn compare_base(root: &Path, base: &str, policy: &Policy, target: &Release) -> Result<()> {
    let oid = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?;
    let oid = std::str::from_utf8(&oid)?.trim();
    let previous = git(root, &["show", &format!("{oid}:{CONFIG}")])?;
    // Compare the recorded declarations even if the base predates current validation rules.
    let previous: Policy =
        toml::from_str(std::str::from_utf8(&previous)?).context("invalid base policy")?;
    ensure!(
        policy.releases.starts_with(&previous.releases),
        "published release history must be append-only"
    );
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
                old.window == current.window,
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
        let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        if text.contains('\0') {
            continue;
        }
        let mut lines = text.lines().enumerate();
        while let Some((index, source_line)) = lines.next() {
            let Some(marker) = marker_suffix(source_line) else {
                continue;
            };
            let location = format!("{}:{}", relative.display(), index + 1);
            let id = marker.trim();
            ensure!(
                marker.starts_with(char::is_whitespace) && valid_id(id),
                "{location}: expected goldfish:compat <change-id>"
            );
            markers.entry(id.to_owned()).or_default().push(Marker {
                location,
                #[cfg(feature = "github-issues")]
                excerpt: std::iter::once(source_line)
                    .chain(lines.clone().take(5).map(|(_, line)| line))
                    .collect::<Vec<_>>()
                    .join("\n"),
            });
        }
    }
    Ok(markers)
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

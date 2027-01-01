use std::{
    collections::BTreeMap,
    fs,
    num::NonZeroUsize,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use goldfish::policy::Policy;
use sha2::{Digest, Sha256};

use crate::repository::{self, Marker, SourceEdit};

#[derive(clap::Args)]
pub struct Mark {
    /// ID of the registered compatibility change
    id: String,
    /// Existing marker or first line of the fallback (repository-relative, 1-based)
    #[arg(long, value_name = "PATH:LINE")]
    at: String,
    /// Number of source lines in the fallback, excluding the marker
    #[arg(long)]
    lines: NonZeroUsize,
    /// Override the source comment prefix (#, //, or --) when inserting a marker
    #[arg(long, value_parser = ["#", "//", "--"], allow_hyphen_values = true)]
    comment_prefix: Option<String>,
    /// Show the marker without writing it
    #[arg(long)]
    dry_run: bool,
}

impl Mark {
    pub fn run(self, root: &Path) -> Result<()> {
        let plan = |text: &str| -> Result<Placement> {
            let policy = Policy::parse(text)?;
            let change = policy
                .changes
                .iter()
                .find(|change| change.id == self.id)
                .with_context(|| format!("unknown compatibility change: {}", self.id))?;
            ensure!(change.retired.is_none(), "{}: already retired", self.id);
            Placement::plan(
                root,
                &self.at,
                self.comment_prefix.as_deref(),
                &self.id,
                Some(self.lines),
            )
        };
        if self.dry_run {
            plan(&fs::read_to_string(root.join(repository::CONFIG))?)?.preview();
        } else {
            repository::edit_policy_and_sources(root, |text, edits| {
                edits.extend(plan(&text)?.into_edit());
                Ok(None)
            })?;
            println!("Recorded counted marker for {} near {}", self.id, self.at);
        }
        Ok(())
    }
}

fn counted_text<'a>(
    mut lines: impl Iterator<Item = &'a str>,
    count: NonZeroUsize,
    location: &str,
) -> Result<String> {
    let mut block = String::new();
    for _ in 0..count.get() {
        let line = lines.next().with_context(|| {
            format!("{location}: lines={count} extends beyond the end of the file")
        })?;
        ensure!(
            repository::marker_suffix(line).is_none(),
            "{location}: counted block contains another Goldfish marker"
        );
        block.push_str(line);
    }
    ensure!(
        !block.trim().is_empty(),
        "{location}: counted block is blank"
    );
    Ok(block)
}

fn checksum(block: &str, next_line: Option<&str>) -> String {
    // Include the line just beyond the block to catch extensions at its end.
    // Source files cannot contain NUL, so the separator is unambiguous.
    let mut digest = Sha256::new();
    digest.update(block.replace("\r\n", "\n"));
    digest.update(b"\0");
    digest.update(next_line.unwrap_or_default().replace("\r\n", "\n"));
    format!("{:x}", digest.finalize())
}

fn block_checksum(after: &str, count: NonZeroUsize, location: &str) -> Result<String> {
    let mut lines = after.split_inclusive('\n');
    let block = counted_text(lines.by_ref(), count, location)?;
    Ok(checksum(&block, lines.next()))
}

pub fn plan_removal(
    root: &Path,
    id: &str,
    markers: &[Marker],
    preview: bool,
) -> Result<Vec<SourceEdit>> {
    let mut files = BTreeMap::<_, Vec<_>>::new();
    for marker in markers {
        ensure!(
            marker.block.is_some(),
            "{}: {id} has a plain marker; remove it manually or use goldfish mark to record a counted block",
            marker.location
        );
        files.entry(&marker.path).or_default().push(marker);
    }
    let mut edits = Vec::new();
    let mut deletions = Vec::new();
    for (path, markers) in files {
        ensure!(
            repository::source_metadata(root, path)?.is_some(),
            "{}: source file is missing",
            path.display()
        );
        let original = fs::read_to_string(root.join(path))?;
        ensure!(
            !original.contains('\0'),
            "{}: source file contains NUL bytes",
            path.display()
        );
        let mut lines = original.split_inclusive('\n').enumerate().peekable();
        let mut offset = 0;
        let mut ranges = Vec::new();
        for marker in markers {
            let block = marker.block.as_ref().unwrap();
            let start = loop {
                let (index, line) = lines.next().with_context(|| {
                    format!("{}: marker moved during retirement", marker.location)
                })?;
                let start = offset;
                offset += line.len();
                if index + 1 == marker.line {
                    let parsed = repository::marker_suffix(line).and_then(repository::parse_marker);
                    ensure!(
                        parsed
                            .as_ref()
                            .is_some_and(|(current_id, current_block)| *current_id == id
                                && current_block.as_ref() == Some(block)),
                        "{}: marker changed during retirement",
                        marker.location
                    );
                    break start;
                }
            };
            let text = counted_text(
                lines.by_ref().map(|(_, line)| line),
                block.lines,
                &marker.location,
            )?;
            ensure!(
                checksum(&text, lines.peek().map(|(_, line)| *line)) == block.checksum,
                "{}: counted block or its ending boundary changed (checksum mismatch); review the block and refresh it with goldfish mark",
                marker.location
            );
            offset += text.len();
            ranges.push(start..offset);
            if preview {
                deletions.push((marker.location.clone(), original[start..offset].to_owned()));
            }
        }
        let mut updated = original.clone();
        for range in ranges.into_iter().rev() {
            updated.replace_range(range, "");
        }
        edits.push(SourceEdit {
            path: path.clone(),
            original,
            updated,
        });
    }
    for (location, text) in deletions {
        println!("Would delete at {location}:");
        for line in text.lines() {
            println!("-{line}");
        }
    }
    Ok(edits)
}

pub struct Placement {
    location: String,
    relative: PathBuf,
    original: String,
    insertion: Option<(Range<usize>, String)>,
}

impl Placement {
    pub fn plan(
        root: &Path,
        at: &str,
        prefix: Option<&str>,
        id: &str,
        count: Option<NonZeroUsize>,
    ) -> Result<Self> {
        let (file, line) = at.rsplit_once(':').context("expected --at PATH:LINE")?;
        let line: std::num::NonZeroUsize =
            line.parse().context("expected a positive line number")?;
        let relative: PathBuf = Path::new(file).components().collect();
        repository::source_metadata(root, &relative)?
            .with_context(|| format!("{file}: expected a regular source file without symlinks"))?;
        let file = relative.to_str().context("source path is not UTF-8")?;
        let paths = repository::source_paths(root, &[file])?;
        ensure!(
            paths
                .split(|&byte| byte == 0)
                .any(|path| path == file.as_bytes()),
            "{file}: source file is ignored or outside the files Goldfish scans"
        );

        let original = fs::read_to_string(root.join(&relative))
            .with_context(|| format!("read {file} as UTF-8"))?;
        ensure!(
            !original.contains('\0'),
            "{file}: source file contains NUL bytes"
        );
        let location = format!("{file}:{line}");
        let mut lines = original.split_inclusive('\n');
        let mut offset = 0;
        let mut previous = "";
        for _ in 1..line.get() {
            previous = lines
                .next()
                .with_context(|| format!("{location}: line does not exist"))?;
            offset += previous.len();
        }
        let source = lines
            .next()
            .with_context(|| format!("{location}: line does not exist"))?;
        ensure!(
            !source.trim().is_empty(),
            "{location}: choose a nonblank source line"
        );
        let existing = [source, previous]
            .into_iter()
            .find(|line| repository::marker_suffix(line).is_some());
        let insertion = if let Some(existing) = existing {
            let suffix = repository::marker_suffix(existing).unwrap();
            let parsed = repository::parse_marker(suffix);
            ensure!(
                parsed
                    .as_ref()
                    .is_some_and(|(existing_id, _)| *existing_id == id),
                "{location}: a different or malformed Goldfish marker is already at this location"
            );
            if let Some(count) = count {
                let (start, following) = if repository::marker_suffix(source).is_some() {
                    (offset, offset + source.len())
                } else {
                    (offset - previous.len(), offset)
                };
                let checksum = block_checksum(&original[following..], count, &location)?;
                let comment = &existing[..existing.len() - suffix.len()];
                let newline = if existing.ends_with("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                let marker = format!("{comment} {id} lines={count} sha256={checksum}{newline}");
                (marker != existing).then_some((start..following, marker))
            } else {
                None
            }
        } else {
            ensure!(
                offset != 0 || !(source.starts_with("#!") || source.starts_with('\u{feff}')),
                "{location}: choose a line after the file header"
            );
            let prefix = match prefix.or_else(|| comment_prefix(&relative)) {
                Some(prefix) => prefix,
                None => bail!("{file}: unknown comment syntax; supply --comment-prefix"),
            };
            let indent = &source[..source.len() - source.trim_start().len()];
            let newline = if source.ends_with("\r\n")
                || (!source.ends_with('\n') && previous.ends_with("\r\n"))
            {
                "\r\n"
            } else {
                "\n"
            };
            let metadata = match count {
                Some(count) => {
                    let checksum = block_checksum(&original[offset..], count, &location)?;
                    format!(" lines={count} sha256={checksum}")
                }
                None => String::new(),
            };
            Some((
                offset..offset,
                format!("{indent}{prefix} goldfish:compat {id}{metadata}{newline}"),
            ))
        };
        Ok(Self {
            location,
            relative,
            original,
            insertion,
        })
    }

    pub fn preview(&self) {
        if let Some((range, marker)) = &self.insertion {
            let action = if range.is_empty() {
                "insert above"
            } else {
                "update marker near"
            };
            println!("Would {action} {}:\n{}", self.location, marker.trim_end());
        } else {
            println!("Marker already present at {}", self.location);
        }
    }

    pub fn into_edit(self) -> Option<SourceEdit> {
        let (range, marker) = self.insertion?;
        let mut updated = self.original.clone();
        updated.replace_range(range, &marker);
        Some(SourceEdit {
            path: self.relative,
            original: self.original,
            updated,
        })
    }
}

fn comment_prefix(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "py" | "sh" | "bash" | "zsh" | "rb" | "pl" | "yaml" | "yml" | "toml" | "nix" => Some("#"),
        "rs" | "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "c" | "h" | "cpp" | "hpp" | "go"
        | "java" | "kt" | "cs" | "swift" | "zig" => Some("//"),
        "sql" | "lua" | "hs" | "elm" => Some("--"),
        _ => None,
    }
}

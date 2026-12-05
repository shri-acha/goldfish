use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};

use crate::repository;

pub struct Placement {
    location: String,
    relative: PathBuf,
    original: String,
    insertion: Option<(usize, String)>,
    permissions: fs::Permissions,
}

impl Placement {
    pub fn plan(root: &Path, at: &str, prefix: Option<&str>, id: &str) -> Result<Self> {
        let (file, line) = at.rsplit_once(':').context("expected --at PATH:LINE")?;
        let line: std::num::NonZeroUsize =
            line.parse().context("expected a positive line number")?;
        let relative: PathBuf = Path::new(file).components().collect();
        let metadata = repository::source_metadata(root, &relative)?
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
        let insertion = if let Some(suffix) =
            repository::marker_suffix(source).or_else(|| repository::marker_suffix(previous))
        {
            ensure!(
                suffix.starts_with(char::is_whitespace) && suffix.trim() == id,
                "{location}: a different or malformed Goldfish marker is already at this location"
            );
            None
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
            Some((
                offset,
                format!("{indent}{prefix} goldfish:compat {id}{newline}"),
            ))
        };
        Ok(Self {
            location,
            relative,
            original,
            insertion,
            permissions: metadata.permissions(),
        })
    }

    pub fn preview(&self) {
        if let Some((_, marker)) = &self.insertion {
            println!(
                "Would insert above {}:\n{}",
                self.location,
                marker.trim_end()
            );
        } else {
            println!("Marker already present at {}", self.location);
        }
    }

    pub fn stage(self, root: &Path) -> Result<StagedPlacement> {
        let mut pending = None;
        if let Some((offset, marker)) = &self.insertion {
            let path = root.join(&self.relative);
            let parent = path
                .parent()
                .context("source file has no parent directory")?;
            let mut file = tempfile::Builder::new()
                .prefix(".goldfish-marker.lock")
                .rand_bytes(0)
                .tempfile_in(parent)
                .with_context(|| {
                    format!(
                        "stage marker in {} (another marker edit may be in progress)",
                        parent.display()
                    )
                })?;
            let (before, after) = self.original.as_bytes().split_at(*offset);
            file.write_all(before)?;
            file.write_all(marker.as_bytes())?;
            file.write_all(after)?;
            file.as_file().set_permissions(self.permissions)?;
            pending = Some(file);
        }
        Ok(StagedPlacement {
            relative: self.relative,
            original: self.original,
            pending,
        })
    }
}

pub struct StagedPlacement {
    relative: PathBuf,
    original: String,
    pending: Option<tempfile::NamedTempFile>,
}

impl StagedPlacement {
    pub fn apply(self, root: &Path) -> Result<()> {
        let path = root.join(&self.relative);
        ensure!(
            repository::source_metadata(root, &self.relative)?.is_some()
                && fs::read_to_string(&path)? == self.original,
            "{} changed since the marker was staged",
            self.relative.display()
        );
        if let Some(pending) = self.pending {
            pending.persist(path)?;
        }
        Ok(())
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

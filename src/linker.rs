use crate::config::{Config, Dotfile};
use crate::error::LinkError;
use crate::expand::{expand_path, expand_path_str};
use crate::state::{DotfileState, State};
use crate::template::{HostContext, TemplateRenderer};
use anyhow::Context;
use chrono::Local;
use colored::Colorize;
use dialoguer::Select;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

/// Strategy for resolving symlink conflicts
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictResolution {
    Skip,
    Overwrite,
    Backup,
    ApplyToAll(ApplyToAllChoice),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyToAllChoice {
    Skip,
    Overwrite,
    Backup,
}

/// Move the entry itself. A link backup preserves its exact destination,
/// including relative paths and broken links.
fn backup_file(target: &Path) -> anyhow::Result<PathBuf> {
    let timestamp = Local::now().format("%Y%m%d_%H%M%S");
    let backup_name = format!(
        "{}.backup.{}",
        target
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("Invalid target path"))?
            .to_string_lossy(),
        timestamp
    );
    let mut backup_path = target.with_file_name(&backup_name);
    let mut suffix = 0;
    while backup_path.is_symlink() || backup_path.try_exists()? {
        suffix += 1;
        backup_path = target.with_file_name(format!("{backup_name}.{suffix}"));
    }
    fs::rename(target, &backup_path)
        .with_context(|| format!("Failed to create backup at {}", backup_path.display()))?;
    Ok(backup_path)
}

/// Remove a target path, handling files, symlinks, and directories
fn remove_target(target: &Path) -> anyhow::Result<()> {
    if target.is_dir() && !target.is_symlink() {
        fs::remove_dir_all(target)
            .with_context(|| format!("Failed to remove directory: {}", target.display()))?;
    } else {
        fs::remove_file(target)
            .with_context(|| format!("Failed to remove file: {}", target.display()))?;
    }
    Ok(())
}

/// Resolve a symlink conflict interactively or with apply-to-all strategy
fn resolve_conflict(
    target: &Path,
    source: &Path,
    apply_to_all: &mut Option<ApplyToAllChoice>,
) -> anyhow::Result<ConflictResolution> {
    // If apply-to-all is set, use that choice
    if let Some(choice) = apply_to_all {
        return Ok(match choice {
            ApplyToAllChoice::Skip => ConflictResolution::Skip,
            ApplyToAllChoice::Overwrite => ConflictResolution::Overwrite,
            ApplyToAllChoice::Backup => ConflictResolution::Backup,
        });
    }

    let is_symlink_to_different = if target.is_symlink() {
        let current_source = fs::read_link(target)?;
        current_source != source
    } else {
        false
    };

    let message = if is_symlink_to_different {
        format!(
            "Target {} is a symlink to a different source. How do you want to proceed?",
            target.display()
        )
    } else {
        format!(
            "Target {} already exists. How do you want to proceed?",
            target.display()
        )
    };

    let choices = vec![
        "[s]kip - Leave existing file/symlink",
        "[o]verwrite - Replace with new symlink",
        "[b]ackup - Backup original, create symlink",
        "[a]pply to all remaining - Use this choice for all conflicts",
    ];

    let selection = Select::new()
        .with_prompt(&message)
        .items(&choices)
        .default(0)
        .interact()?;

    match selection {
        0 => Ok(ConflictResolution::Skip),
        1 => Ok(ConflictResolution::Overwrite),
        2 => Ok(ConflictResolution::Backup),
        3 => {
            let apply_choices = vec!["[s]kip all", "[o]verwrite all", "[b]ackup all"];

            let apply_selection = Select::new()
                .with_prompt("Select action to apply to all remaining conflicts")
                .items(&apply_choices)
                .default(0)
                .interact()?;

            let choice = match apply_selection {
                0 => ApplyToAllChoice::Skip,
                1 => ApplyToAllChoice::Overwrite,
                2 => ApplyToAllChoice::Backup,
                _ => unreachable!(),
            };

            *apply_to_all = Some(choice);

            Ok(ConflictResolution::ApplyToAll(choice))
        }
        _ => unreachable!(),
    }
}

/// Directory where rendered template output lives (`~/.mimic/rendered`).
/// Single owner of this path — the linker writes here, diff/doctor read.
pub fn rendered_dir() -> anyhow::Result<PathBuf> {
    Ok(directories::BaseDirs::new()
        .ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?
        .home_dir()
        .join(".mimic/rendered"))
}

/// Compute the rendered output path for a template source file.
///
/// Uses a stable hash prefix of the source's absolute path to avoid collisions
/// when two templates have the same filename in different directories
/// (e.g., `zsh/config.tmpl` and `git/config.tmpl`).
pub fn rendered_path_for(source: &Path) -> anyhow::Result<PathBuf> {
    let rendered_dir = rendered_dir()?;

    let filename = source
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("Source path has no filename: {}", source.display()))?
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Filename contains invalid UTF-8"))?
        .trim_end_matches(".tmpl")
        .trim_end_matches(".hbs");

    // Use a simple hash of the full source path to disambiguate same-name files
    let source_str = source.to_string_lossy();
    let hash = simple_hash(source_str.as_bytes());
    let unique_name = format!("{}_{}", hash, filename);

    Ok(rendered_dir.join(unique_name))
}

/// Simple non-cryptographic hash for path disambiguation.
fn simple_hash(data: &[u8]) -> String {
    // FNV-1a 64-bit hash, truncated to 8 hex chars for brevity
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in data {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:08x}", hash as u32)
}

/// Result of preparing a target for symlink creation.
enum PrepareResult {
    /// Target is ready; contains optional backup path string.
    Ready(Option<String>),
    /// Conflict was resolved by skipping.
    Skipped,
    /// The correct link is already in place, possibly after a managed swap.
    Linked,
}

/// Shared logic for resolving conflicts, creating backups, removing old targets,
/// and ensuring parent directories exist. Used by both regular and template dotfiles.
fn prepare_target(
    target: &Path,
    link_source: &Path,
    apply_to_all: &mut Option<ApplyToAllChoice>,
    previous: Option<&DotfileState>,
) -> anyhow::Result<PrepareResult> {
    let mut backup_path_str = None;

    let status = LinkStatus::inspect(target, link_source)?;
    if matches!(status, LinkStatus::Correct) {
        return Ok(PrepareResult::Linked);
    }
    if !matches!(status, LinkStatus::Missing) {
        if let Some(entry) = previous {
            anyhow::ensure!(
                entry.manages(target),
                "{} changed since inspection. Review with mimic diff before using --replace.",
                target.display()
            );
            // Swap our own link without displacing the original undo backup.
            let parent = target.parent().context("Missing target directory")?;
            let staging = tempfile::tempdir_in(parent)?;
            let replacement = staging.path().join("link");
            symlink(link_source, &replacement)?;
            fs::rename(replacement, target)?;
            return Ok(PrepareResult::Linked);
        }
        let resolution = resolve_conflict(target, link_source, apply_to_all)?;

        match effective_choice(&resolution) {
            EffectiveChoice::Skip => return Ok(PrepareResult::Skipped),
            EffectiveChoice::Overwrite => {
                remove_target(target)?;
            }
            EffectiveChoice::Backup => {
                backup_path_str = Some(backup_file(target)?.to_string_lossy().into_owned());
            }
        }
    }

    // Ensure parent directories exist
    if let Some(parent) = target.parent()
        && !parent.exists()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create parent directory: {}", parent.display()))?;
    }

    Ok(PrepareResult::Ready(backup_path_str))
}

enum EffectiveChoice {
    Skip,
    Overwrite,
    Backup,
}

fn effective_choice(resolution: &ConflictResolution) -> EffectiveChoice {
    match resolution {
        ConflictResolution::Skip => EffectiveChoice::Skip,
        ConflictResolution::Overwrite => EffectiveChoice::Overwrite,
        ConflictResolution::Backup => EffectiveChoice::Backup,
        ConflictResolution::ApplyToAll(choice) => match choice {
            ApplyToAllChoice::Skip => EffectiveChoice::Skip,
            ApplyToAllChoice::Overwrite => EffectiveChoice::Overwrite,
            ApplyToAllChoice::Backup => EffectiveChoice::Backup,
        },
    }
}

pub(crate) enum LinkStatus {
    Missing,
    NotSymlink,
    Broken,
    ExpectedMissing,
    Wrong(PathBuf),
    Correct,
}

/// Resolve relative destinations against the link's parent, even if a file
/// with the same name exists in mimic's working directory.
pub(crate) fn points_to(target: &Path, dest: &Path, expected: &Path) -> bool {
    if dest.is_absolute() && dest == expected {
        return true;
    }
    matches!((target.canonicalize(), expected.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

impl LinkStatus {
    pub(crate) fn inspect(target: &Path, expected: &Path) -> std::io::Result<Self> {
        let metadata = match target.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::Missing),
            Err(e) => return Err(e),
        };
        if !metadata.is_symlink() {
            return Ok(Self::NotSymlink);
        }
        let dest = fs::read_link(target)?;
        if !target.try_exists()? {
            return Ok(Self::Broken);
        }
        if points_to(target, &dest, expected) {
            Ok(Self::Correct)
        } else if !expected.try_exists()? {
            Ok(Self::ExpectedMissing)
        } else {
            Ok(Self::Wrong(dest))
        }
    }
}

pub(crate) struct Link {
    pub source: PathBuf,
    pub target: PathBuf,
    pub rendered: Option<PathBuf>,
}

impl Link {
    pub(crate) fn resolve(dotfile: &Dotfile) -> anyhow::Result<Self> {
        let source = expand_path_str(&dotfile.source)?;
        let target = expand_path_str(&dotfile.target)?;
        let rendered = dotfile
            .is_template()
            .then(|| rendered_path_for(&source))
            .transpose()?;
        Ok(Self {
            source,
            target,
            rendered,
        })
    }

    pub(crate) fn destination(&self) -> &Path {
        self.rendered.as_deref().unwrap_or(&self.source)
    }

    pub(crate) fn apply(
        &self,
        content: Option<&str>,
        apply_to_all: &mut Option<ApplyToAllChoice>,
        previous: Option<&DotfileState>,
    ) -> anyhow::Result<Option<DotfileState>> {
        if !self.source.try_exists()? {
            anyhow::bail!("Source file does not exist: {}", self.source.display());
        }
        if let Some(path) = &self.rendered {
            let dir = path.parent().context("Missing rendered directory")?;
            fs::create_dir_all(dir)?;
            ensure_mode(dir, 0o700)?;
            if let Some(content) = content {
                crate::files::write_atomic(path, content.as_bytes())?;
                println!("  {} Rendered: {}", "→".bright_black(), path.display());
            }
            ensure_mode(path, 0o600)?;
        }

        // Recheck immediately before resolving a conflict. The target may have
        // changed while the user was reviewing the preview.
        let dest = self.destination();
        let backup_path = match prepare_target(&self.target, dest, apply_to_all, previous)? {
            PrepareResult::Skipped => return Ok(None),
            PrepareResult::Linked => None,
            PrepareResult::Ready(backup) => {
                if let Err(error) = symlink(dest, &self.target) {
                    if let Some(previous) = &backup
                        && !self.target.is_symlink()
                        && !self.target.try_exists()?
                    {
                        fs::rename(previous, &self.target).with_context(|| {
                            format!(
                                "Could not restore backup {previous} after link failure: {error}"
                            )
                        })?;
                    }
                    return Err(error).with_context(|| LinkError::SymlinkFailed {
                        from: dest.display().to_string(),
                        to: self.target.display().to_string(),
                        reason: "symlink system call failed".to_string(),
                    });
                }
                backup
            }
        };
        Ok(Some(DotfileState {
            source: self.source.to_string_lossy().into_owned(),
            target: self.target.to_string_lossy().into_owned(),
            backup_path,
            rendered_path: self
                .rendered
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
        }))
    }
}

fn ensure_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    if path.metadata()?.permissions().mode() & 0o7777 != mode {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

pub fn create_symlink(source: &Path, target: &Path, state: &mut State) -> anyhow::Result<()> {
    create_symlink_with_resolution(source, target, state, &mut None)
}

pub fn create_symlink_with_resolution(
    source: &Path,
    target: &Path,
    state: &mut State,
    apply_to_all: &mut Option<ApplyToAllChoice>,
) -> anyhow::Result<()> {
    let link = Link {
        source: expand_path(source)?,
        target: expand_path(target)?,
        rendered: None,
    };
    if let Some(entry) = link.apply(None, apply_to_all, None)? {
        state.add_dotfile(entry);
    }
    Ok(())
}

pub fn apply_dotfile(
    dotfile: &Dotfile,
    config: &Config,
    host_context: &HostContext,
    state: &mut State,
    apply_to_all: &mut Option<ApplyToAllChoice>,
) -> anyhow::Result<()> {
    let link = Link::resolve(dotfile)?;
    let content = link
        .rendered
        .as_ref()
        .map(|_| TemplateRenderer::new(&config.variables, host_context).render_file(&link.source))
        .transpose()?;
    if let Some(entry) = link.apply(content.as_deref(), apply_to_all, None)? {
        state.add_dotfile(entry);
    }
    Ok(())
}

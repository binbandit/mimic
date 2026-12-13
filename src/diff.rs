use crate::config::{Config, Dotfile, Packages, should_apply_for_roles};
use crate::installer::{HomebrewManager, PackageKind};
use crate::linker::{ApplyToAllChoice, Link, LinkStatus};
use crate::state::DotfileState;
use crate::template::{HostContext, TemplateRenderer};
use anyhow::Result;
use colored::Colorize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Add {
        resource_type: ResourceType,
        description: String,
    },
    Modify {
        resource_type: ResourceType,
        description: String,
        reason: String,
    },
    Remove {
        resource_type: ResourceType,
        description: String,
        reason: String,
    },
    AlreadyCorrect {
        description: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResourceType {
    Dotfile,
    Package,
}

impl std::fmt::Display for ResourceType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Dotfile => "dotfile",
            Self::Package => "package",
        })
    }
}

impl Change {
    pub fn format(&self) -> String {
        match self {
            Self::Add {
                resource_type,
                description,
            } => format!(
                "{} {resource_type} {}",
                "+".green().bold(),
                description.white()
            ),
            Self::Modify {
                resource_type,
                description,
                reason,
            } => format!(
                "{} {resource_type} {} ({})",
                "~".yellow().bold(),
                description.white(),
                reason.yellow()
            ),
            Self::Remove {
                resource_type,
                description,
                reason,
            } => format!(
                "{} {resource_type} {} ({})",
                "-".red().bold(),
                description.white(),
                reason.red()
            ),
            Self::AlreadyCorrect { description } => {
                format!("{} {}", "✓".bright_black(), description.bright_black())
            }
        }
    }
}

pub(crate) struct DotfileCheck {
    pub link: Link,
    status: DotfileStatus,
}

enum DotfileStatus {
    Add,
    Modify(String),
    Current,
    Permissions,
    Drift(String),
    RenderFailed(anyhow::Error),
}

impl DotfileCheck {
    pub(crate) fn inspect(dotfile: &Dotfile, renderer: Option<&TemplateRenderer>) -> Result<Self> {
        let link = Link::resolve(dotfile)?;
        let status = DotfileStatus::inspect(&link, renderer)?;
        Ok(Self { link, status })
    }

    pub(crate) fn current(&self) -> bool {
        matches!(self.status, DotfileStatus::Current)
    }

    pub(crate) fn change(&self) -> Change {
        let target = self.link.target.display();
        let reason = match &self.status {
            DotfileStatus::Add => {
                return Change::Add {
                    resource_type: ResourceType::Dotfile,
                    description: format!("{target} → {}", self.link.source.display()),
                };
            }
            DotfileStatus::Current => {
                return Change::AlreadyCorrect {
                    description: target.to_string(),
                };
            }
            DotfileStatus::Modify(reason) => reason.clone(),
            DotfileStatus::Permissions => "rendered file or directory permissions changed".into(),
            DotfileStatus::Drift(_) => {
                "rendered content drifted (live file edited or template/variables changed)".into()
            }
            DotfileStatus::RenderFailed(error) => format!("template render failed: {error}"),
        };
        Change::Modify {
            resource_type: ResourceType::Dotfile,
            description: target.to_string(),
            reason,
        }
    }

    pub(crate) fn apply(
        &self,
        renderer: &TemplateRenderer,
        choice: &mut Option<ApplyToAllChoice>,
        previous: Option<&DotfileState>,
    ) -> Result<Option<DotfileState>> {
        let fresh;
        let content = match &self.status {
            DotfileStatus::Drift(replacement) => Some(replacement.as_str()),
            DotfileStatus::RenderFailed(error) => anyhow::bail!("{error}"),
            DotfileStatus::Add | DotfileStatus::Modify(_) if self.link.rendered.is_some() => {
                fresh = renderer.render_file(&self.link.source)?;
                Some(fresh.as_str())
            }
            _ => None,
        };
        self.link.apply(content, choice, previous)
    }
}

impl DotfileStatus {
    fn inspect(link: &Link, renderer: Option<&TemplateRenderer>) -> Result<Self> {
        if !link.source.try_exists()? {
            return Ok(Self::Modify(format!(
                "source missing: {}",
                link.source.display()
            )));
        }
        let expected = link.destination();
        Ok(match LinkStatus::inspect(&link.target, expected)? {
            LinkStatus::Missing => Self::Add,
            LinkStatus::NotSymlink => Self::Modify("exists but is not a symlink".into()),
            LinkStatus::Broken => Self::Modify("broken symlink (points to a missing file)".into()),
            LinkStatus::ExpectedMissing => {
                Self::Modify(format!("expected source missing: {}", expected.display()))
            }
            LinkStatus::Wrong(dest) => {
                Self::Modify(format!("points to wrong target: {}", dest.display()))
            }
            LinkStatus::Correct => {
                let (Some(renderer), Some(path)) = (renderer, &link.rendered) else {
                    return Ok(Self::Current);
                };
                match renderer.render_file(&link.source) {
                    Err(error) => Self::RenderFailed(error),
                    Ok(fresh) if fs::read(path)? != fresh.as_bytes() => Self::Drift(fresh),
                    Ok(_) if path.symlink_metadata()?.is_symlink() => {
                        Self::Modify("rendered output is a symlink".into())
                    }
                    Ok(_)
                        if path.metadata()?.permissions().mode() & 0o7777 != 0o600
                            || path.parent().unwrap().metadata()?.permissions().mode() & 0o7777
                                != 0o700 =>
                    {
                        Self::Permissions
                    }
                    Ok(_) => Self::Current,
                }
            }
        })
    }
}

pub(crate) struct PackageCheck<'a> {
    pub kind: PackageKind,
    pub name: &'a str,
    pub installed: bool,
}

impl PackageCheck<'_> {
    pub(crate) fn change(&self) -> Change {
        if self.installed {
            Change::AlreadyCorrect {
                description: format!("{}: {}", self.kind.label(), self.name),
            }
        } else {
            let kind = match self.kind {
                PackageKind::Formula => "formula",
                PackageKind::Cask => "cask",
                PackageKind::Zerobrew => "zb",
            };
            Change::Add {
                resource_type: ResourceType::Package,
                description: format!("{} ({kind})", self.name),
            }
        }
    }
}

/// A single command may compare both declared and undeclared packages.
/// A missing executable means no matches for diff, but is an error for clean.
#[derive(Default)]
pub(crate) struct PackageInventory {
    lists: HashMap<PackageKind, Option<HashSet<String>>>,
}

impl PackageInventory {
    pub(crate) fn get(&mut self, kind: PackageKind) -> Result<Option<&HashSet<String>>> {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.lists.entry(kind) {
            slot.insert(kind.try_list()?.map(|names| names.into_iter().collect()));
        }
        Ok(self.lists[&kind].as_ref())
    }

    pub(crate) fn check<'a>(
        &mut self,
        packages: &'a Packages,
        roles: Option<&[String]>,
    ) -> Result<Vec<PackageCheck<'a>>> {
        let brew = packages.homebrew.iter().map(|p| {
            let kind = if p.pkg_type == "cask" {
                PackageKind::Cask
            } else {
                PackageKind::Formula
            };
            (kind, p)
        });
        let zb = packages.zerobrew.iter().map(|p| (PackageKind::Zerobrew, p));
        let mut seen = HashSet::new();
        let mut checks = Vec::new();
        for (kind, package) in brew.chain(zb) {
            if roles.is_some_and(|roles| {
                !should_apply_for_roles(&package.only_roles, &package.skip_roles, roles)
            }) {
                continue;
            }
            let name = package.name.as_str();
            if seen.insert((kind, name)) {
                let installed = self
                    .get(kind)?
                    .is_some_and(|packages| packages.contains(name));
                checks.push(PackageCheck {
                    kind,
                    name,
                    installed,
                });
            }
        }
        Ok(checks)
    }
}

#[derive(Default)]
pub struct DiffEngine;

impl DiffEngine {
    pub fn new() -> Self {
        Self
    }

    /// Kept for callers of the original constructor. The manager is stateless
    /// and installed lists live only for the duration of a single diff.
    pub fn with_homebrew(_: HomebrewManager) -> Self {
        Self
    }

    pub fn diff(&self, config: &Config) -> Result<Vec<Change>> {
        let mut changes = self.diff_dotfiles(config, None)?;
        changes.extend(self.diff_packages(config)?);
        Ok(changes)
    }

    /// Supplying a host also checks template content for drift.
    pub fn diff_dotfiles(
        &self,
        config: &Config,
        host: Option<&HostContext>,
    ) -> Result<Vec<Change>> {
        let renderer = host.map(|host| TemplateRenderer::new(&config.variables, host));
        config
            .dotfiles
            .iter()
            .map(|d| Ok(DotfileCheck::inspect(d, renderer.as_ref())?.change()))
            .collect()
    }

    pub fn diff_packages(&self, config: &Config) -> Result<Vec<Change>> {
        let packages = config.packages.normalized();
        Ok(PackageInventory::default()
            .check(&packages, None)?
            .iter()
            .map(PackageCheck::change)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_change_format_add() {
        let change = Change::Add {
            resource_type: ResourceType::Dotfile,
            description: "~/.vimrc → dotfiles/vimrc".to_string(),
        };
        let formatted = change.format();
        assert!(formatted.contains("+"));
        assert!(formatted.contains("dotfile"));
    }

    #[test]
    fn test_change_format_modify() {
        let change = Change::Modify {
            resource_type: ResourceType::Dotfile,
            description: "~/.zshrc".to_string(),
            reason: "points to wrong target".to_string(),
        };
        let formatted = change.format();
        assert!(formatted.contains("~"));
        assert!(formatted.contains("wrong target"));
    }

    #[test]
    fn test_change_format_already_correct() {
        let change = Change::AlreadyCorrect {
            description: "~/.bashrc".to_string(),
        };
        let formatted = change.format();
        assert!(formatted.contains("✓"));
    }

    #[test]
    fn test_expand_path_with_tilde() {
        let result = crate::expand::expand_path_str("~/test");
        assert!(result.is_ok());
        let expanded = result.unwrap();
        assert!(!expanded.to_string_lossy().contains("~"));
    }

    #[test]
    fn test_template_diff_missing_rendered_file_returns_modify_not_error() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!("mimic_diff_test_{}", unique));
        fs::create_dir_all(&base).unwrap();

        let source = base.join("template.conf.hbs");
        let target = base.join("target.conf");
        let actual = base.join("actual.conf");

        fs::write(&source, "name={{name}}\n").unwrap();
        fs::write(&actual, "rendered=true\n").unwrap();
        symlink(&actual, &target).unwrap();

        let dotfile = Dotfile {
            source: source.to_string_lossy().to_string(),
            target: target.to_string_lossy().to_string(),
            template: false,
            only_roles: None,
            skip_roles: None,
        };

        let change = DotfileCheck::inspect(&dotfile, None).unwrap().change();

        match change {
            Change::Modify { reason, .. } => {
                assert!(reason.contains("expected source missing:"));
            }
            other => panic!("expected Modify, got {:?}", other),
        }

        let _ = fs::remove_file(&target);
        let _ = fs::remove_file(&actual);
        let _ = fs::remove_file(&source);
        let _ = fs::remove_dir_all(&base);
    }
}

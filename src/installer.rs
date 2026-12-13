use crate::error::InstallError;
use crate::spinner::Spinner;
use crate::state::{State, TrackedPackages};
use anyhow::{Result, anyhow};
use std::collections::HashSet;
use std::process::Command;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum PackageKind {
    Formula,
    Cask,
    Zerobrew,
}

impl PackageKind {
    pub(crate) fn manager(self) -> &'static str {
        match self {
            Self::Formula | Self::Cask => "brew",
            Self::Zerobrew => "zb",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Formula => "brew formula",
            Self::Cask => "brew cask",
            Self::Zerobrew => "zb",
        }
    }

    pub(crate) fn unavailable(self) -> anyhow::Error {
        match self {
            Self::Formula | Self::Cask => {
                anyhow!("Homebrew not found. Please install Homebrew from https://brew.sh")
            }
            Self::Zerobrew => {
                anyhow!("zerobrew not found. Please install zerobrew from https://zerobrew.rs")
            }
        }
    }

    fn query(self, args: &[&str]) -> Result<Option<Vec<String>>> {
        let manager = self.manager();
        match Command::new(manager).args(args).output() {
            Ok(output) if output.status.success() => Ok(Some(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect(),
            )),
            Ok(output) => Err(anyhow!(
                "{manager} {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr)
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(anyhow!("Failed to execute {manager}: {e}")),
        }
    }

    pub(crate) fn try_list(self) -> Result<Option<Vec<String>>> {
        self.query(match self {
            Self::Formula => &["list", "--formula", "-1"],
            Self::Cask => &["list", "--cask", "-1"],
            Self::Zerobrew => &["list"],
        })
    }

    pub(crate) fn list(self) -> Result<Vec<String>> {
        self.try_list()?.ok_or_else(|| self.unavailable())
    }

    fn run(self, args: &[&str], names: &[&str]) -> Result<()> {
        let manager = self.manager();
        let action = args.join(" ");
        let spinner = Spinner::new(format!("{manager} {action} ({} packages)...", names.len()));
        let output = Command::new(manager).args(args).args(names).output();
        spinner.finish_and_clear();
        match output {
            Ok(output) if output.status.success() => Ok(()),
            Ok(output) => Err(InstallError::CommandFailed {
                command: format!("{manager} {action} {}", names.join(" ")),
                exit_code: output.status.code().unwrap_or(-1),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }
            .into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(self.unavailable()),
            Err(e) => Err(anyhow!("Failed to execute {manager}: {e}")),
        }
    }

    pub(crate) fn uninstall(self, names: &[&str]) -> Result<Vec<String>> {
        if !names.is_empty() {
            self.run(&["uninstall"], names)?;
        }
        Ok(Vec::new())
    }

    /// Execute just the missing part of a plan. Failed batches may have
    /// installed a subset. Only in that case do we need a second inventory.
    pub(crate) fn install_missing(
        self,
        names: &[&str],
        tracked: &mut TrackedPackages,
    ) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let args: &[&str] = match self {
            Self::Cask => &["install", "--cask"],
            _ => &["install"],
        };
        match self.run(args, names) {
            Ok(()) => {
                for name in names {
                    tracked.record(self.manager(), name);
                }
                Ok(())
            }
            Err(error) => {
                if self != Self::Cask
                    && error.is::<InstallError>()
                    && let Ok(installed) = self.list()
                {
                    let installed: HashSet<_> = installed.into_iter().collect();
                    for name in names {
                        if installed.contains(*name) {
                            tracked.record(self.manager(), name);
                        }
                    }
                }
                Err(error)
            }
        }
    }

    // Standalone callers have no preview. Take one snapshot before installing.
    pub(crate) fn install(
        self,
        names: &[&str],
        state: &mut State,
    ) -> Result<Vec<String>, Vec<(String, anyhow::Error)>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let installed: HashSet<_> = self
            .list()
            .map_err(|error| vec![(format!("{} list", self.manager()), error)])?
            .into_iter()
            .collect();
        let mut tracked = TrackedPackages::new(state);
        let mut missing = Vec::new();
        for &name in names {
            if installed.contains(name) {
                tracked.record(self.manager(), name);
            } else {
                missing.push(name);
            }
        }
        self.install_missing(&missing, &mut tracked)
            .map_err(|error| {
                vec![(
                    format!("{} install {}", self.manager(), missing.join(" ")),
                    error,
                )]
            })?;
        Ok(missing.into_iter().map(str::to_owned).collect())
    }
}

#[derive(Default)]
pub struct HomebrewManager;

impl HomebrewManager {
    pub fn new() -> Self {
        Self
    }

    pub fn list_installed(&self) -> Result<Vec<String>> {
        PackageKind::Formula.list()
    }

    pub fn list_installed_casks(&self) -> Result<Vec<String>> {
        PackageKind::Cask.list()
    }

    pub fn is_installed(&self, name: &str) -> Result<bool> {
        Ok(self
            .try_list_installed_formulae()?
            .is_some_and(|packages| packages.iter().any(|p| p == name)))
    }

    pub fn is_installed_cask(&self, name: &str) -> Result<bool> {
        Ok(self
            .try_list_installed_casks()?
            .is_some_and(|packages| packages.iter().any(|p| p == name)))
    }

    pub fn try_list_installed_formulae(&self) -> Result<Option<Vec<String>>> {
        PackageKind::Formula.try_list()
    }

    pub fn try_list_installed_casks(&self) -> Result<Option<Vec<String>>> {
        PackageKind::Cask.try_list()
    }

    pub fn list_installed_any(&self) -> Result<Option<Vec<String>>> {
        let Some(mut packages) = self.try_list_installed_formulae()? else {
            return Ok(None);
        };
        packages.extend(self.try_list_installed_casks()?.unwrap_or_default());
        Ok(Some(packages))
    }

    /// Clean must exclude formulae installed only as dependencies.
    pub fn list_leaves(&self) -> Result<Vec<String>> {
        PackageKind::Formula
            .query(&["leaves"])?
            .ok_or_else(|| PackageKind::Formula.unavailable())
    }

    pub fn uninstall_many(&self, names: &[&str]) -> Result<Vec<String>> {
        PackageKind::Formula.uninstall(names)
    }

    pub fn install_cask(&self, name: &str, state: &mut State) -> Result<()> {
        let mut tracked = TrackedPackages::new(state);
        if self.is_installed_cask(name)? {
            tracked.record("brew", name);
            return Ok(());
        }
        PackageKind::Cask.install_missing(&[name], &mut tracked)
    }

    pub fn install_many_formulae(
        &self,
        names: &[&str],
        state: &mut State,
    ) -> Result<Vec<String>, Vec<(String, anyhow::Error)>> {
        PackageKind::Formula.install(names, state)
    }
}

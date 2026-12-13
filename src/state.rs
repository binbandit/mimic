use crate::hooks::Hook;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DotfileState {
    pub source: String,
    pub target: String,
    pub backup_path: Option<String>,
    #[serde(default)]
    pub rendered_path: Option<String>,
}

impl DotfileState {
    pub(crate) fn manages(&self, target: &Path) -> bool {
        let recorded = self.rendered_path.as_ref().unwrap_or(&self.source);
        fs::read_link(target)
            .is_ok_and(|dest| crate::linker::points_to(target, &dest, Path::new(recorded)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageState {
    pub name: String,
    pub manager: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct State {
    pub active_host: Option<String>,
    pub applied_commit: Option<String>,
    pub applied_at: DateTime<Utc>,
    pub dotfiles: Vec<DotfileState>,
    pub packages: Vec<PackageState>,
    // Older state files stored entire hook definitions, including shell commands.
    #[serde(default, skip_serializing)]
    pub hooks: Vec<Hook>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hook_runs: BTreeMap<String, String>,
}

impl State {
    /// Create a new empty state
    pub fn new() -> Self {
        Self {
            active_host: None,
            applied_commit: None,
            applied_at: Utc::now(),
            dotfiles: Vec::new(),
            packages: Vec::new(),
            hooks: Vec::new(),
            hook_runs: BTreeMap::new(),
        }
    }

    /// Load state from file. Returns empty state if file doesn't exist.
    pub fn load<P: AsRef<Path>>(path: P) -> Result<Self, std::io::Error> {
        let path = path.as_ref();

        let content = match fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::new()),
            result => result?,
        };
        let state: State = toml::from_str(&content)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

        Ok(state)
    }

    /// Save state to file using atomic write pattern
    pub fn save<P: AsRef<Path>>(&self, path: P) -> Result<(), std::io::Error> {
        let content = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        crate::files::write_atomic(path.as_ref(), content.as_bytes())
    }

    pub fn add_dotfile(&mut self, dotfile: DotfileState) {
        let position = self
            .dotfiles
            .iter()
            .position(|d| d.target == dotfile.target);
        self.record_dotfile(position, dotfile);
    }

    pub(crate) fn track_dotfiles(&mut self) -> TrackedDotfiles<'_> {
        let positions = self
            .dotfiles
            .iter()
            .enumerate()
            .map(|(i, d)| (d.target.clone(), i))
            .collect();
        TrackedDotfiles {
            state: self,
            changed: false,
            positions,
        }
    }

    fn record_dotfile(&mut self, position: Option<usize>, mut dotfile: DotfileState) -> bool {
        if let Some(i) = position {
            // Reapplying a correct link must preserve the original backup for undo.
            let existing = &mut self.dotfiles[i];
            if dotfile.backup_path.is_none() {
                dotfile.backup_path.clone_from(&existing.backup_path);
            }
            if *existing == dotfile {
                return false;
            }
            *existing = dotfile;
        } else {
            self.dotfiles.push(dotfile);
        }
        self.applied_at = Utc::now();
        true
    }

    /// Add or update a package in the state.
    /// If a package with the same name already exists, it is replaced.
    pub fn add_package(&mut self, package: PackageState) {
        if let Some(existing) = self.packages.iter_mut().find(|p| p.name == package.name) {
            *existing = package;
        } else {
            self.packages.push(package);
        }
        self.applied_at = Utc::now();
    }

    /// Remove a dotfile by target path. Target is the unique key for dotfile
    /// entries (see `add_dotfile`); several targets may share one source.
    pub fn remove_dotfile(&mut self, target: &str) {
        self.dotfiles.retain(|d| d.target != target);
        self.applied_at = Utc::now();
    }

    /// Clear all state
    pub fn clear(&mut self) {
        self.applied_commit = None;
        self.dotfiles.clear();
        self.packages.clear();
        self.hooks.clear();
        self.hook_runs.clear();
        self.applied_at = Utc::now();
    }
}

/// Index the ordered state once per apply. A package name is the state key.
pub(crate) struct TrackedPackages<'a> {
    state: &'a mut State,
    positions: HashMap<String, usize>,
    pub changed: bool,
}

impl<'a> TrackedPackages<'a> {
    pub(crate) fn new(state: &'a mut State) -> Self {
        let positions = state
            .packages
            .iter()
            .enumerate()
            .map(|(i, package)| (package.name.clone(), i))
            .collect();
        Self {
            state,
            positions,
            changed: false,
        }
    }

    pub(crate) fn record(&mut self, manager: &str, name: &str) {
        if let Some(&index) = self.positions.get(name) {
            let existing = &mut self.state.packages[index];
            if existing.manager == manager {
                return;
            }
            existing.manager = manager.into();
        } else {
            self.positions
                .insert(name.into(), self.state.packages.len());
            self.state.packages.push(PackageState {
                name: name.into(),
                manager: manager.into(),
            });
        }
        self.changed = true;
        self.state.applied_at = Utc::now();
    }
}

pub(crate) struct TrackedDotfiles<'a> {
    pub changed: bool,
    state: &'a mut State,
    positions: HashMap<String, usize>,
}

impl TrackedDotfiles<'_> {
    pub fn get(&self, target: &Path) -> Option<&DotfileState> {
        let index = self.positions.get(target.to_str()?)?;
        self.state.dotfiles.get(*index)
    }

    pub fn record(&mut self, entry: DotfileState) {
        let position = self.positions.get(&entry.target).copied();
        if position.is_none() {
            self.positions
                .insert(entry.target.clone(), self.state.dotfiles.len());
        }
        self.changed |= self.state.record_dotfile(position, entry);
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_state_new() {
        let state = State::new();
        assert!(state.applied_commit.is_none());
        assert_eq!(state.dotfiles.len(), 0);
        assert_eq!(state.packages.len(), 0);
    }

    #[test]
    fn test_add_operations() {
        let mut state = State::new();

        state.add_dotfile(DotfileState {
            source: "test".to_string(),
            target: "test_target".to_string(),
            backup_path: None,
            rendered_path: None,
        });

        state.add_package(PackageState {
            name: "test_pkg".to_string(),
            manager: "brew".to_string(),
        });

        assert_eq!(state.dotfiles.len(), 1);
        assert_eq!(state.packages.len(), 1);
    }
}

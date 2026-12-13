use crate::installer::PackageKind;
use crate::state::State;
use anyhow::Result;

#[derive(Default)]
pub struct ZerobrewManager;

impl ZerobrewManager {
    pub fn new() -> Self {
        Self
    }

    pub fn try_list_installed(&self) -> Result<Option<Vec<String>>> {
        PackageKind::Zerobrew.try_list()
    }

    pub fn list_installed(&self) -> Result<Vec<String>> {
        PackageKind::Zerobrew.list()
    }

    pub fn uninstall_many(&self, names: &[&str]) -> Result<Vec<String>> {
        PackageKind::Zerobrew.uninstall(names)
    }

    pub fn install_many(
        &self,
        names: &[&str],
        state: &mut State,
    ) -> Result<Vec<String>, Vec<(String, anyhow::Error)>> {
        PackageKind::Zerobrew.install(names, state)
    }
}

mod plan;
mod tools;
pub(crate) use plan::{HookInputs, HookPlan, Selection};
pub(crate) use tools::fish_plugins_path;

use colored::Colorize;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Hook {
    #[serde(rename = "rustup")]
    Rustup {
        toolchains: Vec<String>,
        components: Vec<String>,
        targets: Vec<String>,
        #[serde(default)]
        default: Option<String>,
        #[serde(default)]
        only_roles: Option<Vec<String>>,
        #[serde(default)]
        skip_roles: Option<Vec<String>>,
    },
    #[serde(rename = "cargo-install")]
    CargoInstall {
        packages: Vec<CargoPackage>,
        #[serde(default)]
        only_roles: Option<Vec<String>>,
        #[serde(default)]
        skip_roles: Option<Vec<String>>,
    },
    #[serde(rename = "mise")]
    Mise {
        #[serde(default)]
        only_roles: Option<Vec<String>>,
        #[serde(default)]
        skip_roles: Option<Vec<String>>,
    },
    #[serde(rename = "pnpm-global")]
    PnpmGlobal {
        packages: Vec<String>,
        #[serde(default)]
        only_roles: Option<Vec<String>>,
        #[serde(default)]
        skip_roles: Option<Vec<String>>,
    },
    #[serde(rename = "uv-python")]
    UvPython {
        version: String,
        symlinks: HashMap<String, String>,
        #[serde(default)]
        only_roles: Option<Vec<String>>,
        #[serde(default)]
        skip_roles: Option<Vec<String>>,
    },
    Fisher {
        #[serde(default)]
        only_roles: Option<Vec<String>>,
        #[serde(default)]
        skip_roles: Option<Vec<String>>,
    },
    #[serde(rename = "command")]
    Command {
        #[serde(default)]
        run: RunPolicy,
        #[serde(default)]
        watch: Vec<String>,
        name: String,
        command: String,
        on_failure: FailureMode,
        #[serde(default)]
        only_roles: Option<Vec<String>>,
        #[serde(default)]
        skip_roles: Option<Vec<String>>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CargoPackage {
    pub name: String,
    pub git: String,
    #[serde(default)]
    pub bin: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum FailureMode {
    #[default]
    Continue,
    Fail,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RunPolicy {
    #[default]
    Always,
    Once,
    OnChange,
    Update,
    Manual,
}

impl Hook {
    pub fn name(&self) -> String {
        match self {
            Hook::Rustup { .. } => "rustup".to_string(),
            Hook::CargoInstall { .. } => "cargo-install".to_string(),
            Hook::Mise { .. } => "mise".to_string(),
            Hook::Fisher { .. } => "fisher".to_string(),
            Hook::PnpmGlobal { .. } => "pnpm-global".to_string(),
            Hook::UvPython { .. } => "uv-python".to_string(),
            Hook::Command { name, .. } => name.clone(),
        }
    }

    pub fn only_roles(&self) -> &Option<Vec<String>> {
        match self {
            Hook::Rustup { only_roles, .. } => only_roles,
            Hook::CargoInstall { only_roles, .. } => only_roles,
            Hook::Fisher { only_roles, .. } | Hook::Mise { only_roles, .. } => only_roles,
            Hook::PnpmGlobal { only_roles, .. } => only_roles,
            Hook::UvPython { only_roles, .. } => only_roles,
            Hook::Command { only_roles, .. } => only_roles,
        }
    }

    pub fn skip_roles(&self) -> &Option<Vec<String>> {
        match self {
            Hook::Rustup { skip_roles, .. } => skip_roles,
            Hook::CargoInstall { skip_roles, .. } => skip_roles,
            Hook::Fisher { skip_roles, .. } | Hook::Mise { skip_roles, .. } => skip_roles,
            Hook::PnpmGlobal { skip_roles, .. } => skip_roles,
            Hook::UvPython { skip_roles, .. } => skip_roles,
            Hook::Command { skip_roles, .. } => skip_roles,
        }
    }
}

/// Standalone callers have no persisted run history.
pub fn execute_hooks(hooks: &[Hook], host_roles: &[String], verbose: bool) -> anyhow::Result<()> {
    let host = crate::template::HostContext {
        name: "default".into(),
        roles: host_roles.to_vec(),
    };
    let mut state = crate::state::State::new();
    HookPlan::build(
        hooks,
        &host,
        &state,
        Selection::Apply,
        HookInputs::default(),
    )?
    .execute(&mut state, verbose)?;
    Ok(())
}

/// Run a hook command. In verbose mode output is inherited; otherwise stdout
/// is discarded and stderr is captured, then echoed (last 20 lines) when the
/// command fails so the cause isn't thrown away.
fn run_hook_command(cmd: &mut Command, verbose: bool) -> anyhow::Result<std::process::ExitStatus> {
    if verbose {
        return Ok(cmd
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()?);
    }

    let output = cmd.stdout(Stdio::null()).stderr(Stdio::piped()).output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let lines: Vec<&str> = stderr.trim().lines().collect();
        let start = lines.len().saturating_sub(20);
        for line in &lines[start..] {
            eprintln!("    {}", line.bright_black());
        }
    }
    Ok(output.status)
}

/// rustup may be installed earlier in the plan with --no-modify-path.
fn cargo_bin(name: &str) -> std::path::PathBuf {
    if command_exists(name) {
        return name.into();
    }
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| home::home_dir().map(|h| h.join(".cargo")))
        .unwrap_or_else(|| std::path::PathBuf::from(".cargo"));
    cargo_home.join("bin").join(name)
}

fn command_exists(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| {
        dir.join(name)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hook_name() {
        let hook = Hook::Rustup {
            toolchains: vec![],
            components: vec![],
            targets: vec![],
            default: None,
            only_roles: None,
            skip_roles: None,
        };
        assert_eq!(hook.name(), "rustup");

        let hook = Hook::Command {
            run: RunPolicy::Always,
            watch: Vec::new(),
            name: "test".to_string(),
            command: "echo test".to_string(),
            on_failure: FailureMode::Continue,
            only_roles: None,
            skip_roles: None,
        };
        assert_eq!(hook.name(), "test");
    }

    #[test]
    fn test_command_exists() {
        assert!(command_exists("sh"));
        assert!(!command_exists(
            "this_command_definitely_does_not_exist_12345"
        ));
    }

    #[test]
    fn test_failure_mode_default() {
        let mode = FailureMode::default();
        assert_eq!(mode, FailureMode::Continue);
    }
}

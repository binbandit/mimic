//! Native hook inspection is read-only. Commands that can change a toolchain
//! go into the ordered plan, after the packages that supply these tools.
use super::plan::{Action, HookPlan, run};
use super::{Hook, HookInputs, cargo_bin};
use crate::expand::expand_path_str;
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn command(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd
}

/// Missing executables may be supplied by the package phase of the same plan.
fn inspect(mut cmd: Command) -> Result<Option<String>> {
    let output = match cmd.env("RUSTUP_AUTO_INSTALL", "0").output() {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        output.status.success(),
        "Could not inspect {}: {}",
        cmd.get_program().to_string_lossy(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(Some(String::from_utf8(output.stdout)?))
}

pub(super) fn plan(hook: &Hook, inputs: HookInputs, plan: &mut HookPlan) -> Result<()> {
    match hook {
        Hook::Rustup {
            toolchains,
            components,
            targets,
            default,
            ..
        } => rustup(plan, toolchains, components, targets, default.as_deref())?,
        Hook::Mise { .. } => {
            let home = home::home_dir().context("Cannot determine home directory")?;
            let mut ls = command("mise", &["ls", "--global", "--missing", "--json"]);
            ls.current_dir(&home).env("MISE_OFFLINE", "1");
            let missing = if inputs.mise {
                true
            } else if let Some(json) = inspect(ls)? {
                let tools: serde_json::Value = serde_json::from_str(&json)?;
                match tools {
                    serde_json::Value::Object(map) => !map.is_empty(),
                    serde_json::Value::Array(array) => !array.is_empty(),
                    _ => bail!("Unexpected mise ls output"),
                }
            } else {
                true
            };
            if missing {
                let mut install = command("mise", &["install"]);
                install.current_dir(home);
                plan.command("mise install", install);
            }
        }
        Hook::CargoInstall { packages, .. } => {
            let cargo = cargo_bin("cargo");
            let list = inspect(command(&cargo, &["install", "--list"]))?.unwrap_or_default();
            for package in packages {
                let binary = package.bin.as_deref().unwrap_or(&package.name);
                let present = list
                    .lines()
                    .any(|line| line.starts_with(' ') && line.trim() == binary);
                if !present {
                    let mut cmd = command(
                        &cargo,
                        &["install", &package.name, "--git", &package.git, "--locked"],
                    );
                    if let Some(bin) = &package.bin {
                        cmd.args(["--bin", bin]);
                    }
                    plan.command(format!("cargo install {}", package.name), cmd);
                }
            }
        }
        Hook::PnpmGlobal { packages, .. } => {
            let list = inspect(command("pnpm", &["list", "-g", "--depth", "0", "--json"]))?;
            let installed = list
                .as_deref()
                .map(serde_json::from_str::<serde_json::Value>)
                .transpose()?;
            let deps = installed
                .as_ref()
                .and_then(|v| v.pointer("/0/dependencies"));
            for package in packages {
                if !deps.is_some_and(|deps| deps.get(package).is_some()) {
                    plan.command(
                        format!("pnpm add -g {package}"),
                        command("pnpm", &["add", "-g", package]),
                    );
                }
            }
        }
        Hook::UvPython {
            version, symlinks, ..
        } => {
            let python = Python {
                version: version.clone(),
                links: symlinks
                    .values()
                    .map(|path| expand_path_str(path))
                    .collect::<Result<_>>()?,
            };
            let active = python.find()?;
            if active.is_none_or(|bin| python.links.iter().any(|link| !correct_link(link, &bin))) {
                plan.push(format!("uv python {version}"), Action::Python(python));
            }
        }
        Hook::Fisher { .. } => {
            if inputs.fish_plugins || !fisher_current()? {
                plan.command("fisher update", command("fish", &["-c", "fisher update"]));
            }
        }
        Hook::Command { .. } => unreachable!("command hooks have explicit policies"),
    }
    Ok(())
}

pub(crate) fn fish_plugins_path() -> Result<PathBuf> {
    let config = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => expand_path_str("~/.config")?,
    };
    Ok(config.join("fish/fish_plugins"))
}

fn fisher_current() -> Result<bool> {
    let desired = match fs::read_to_string(fish_plugins_path()?) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    // --no-config skips startup scripts and, on Fish 4, universal variables.
    // Let Fish decode the serialized list without evaluating its contents.
    let read_plugins = r#"
        if set -q _fisher_plugins
            printf '%s\n' $_fisher_plugins
        else if test -f $__fish_config_dir/fish_variables
            string replace -rf '^SETUVAR _fisher_plugins:' '' <$__fish_config_dir/fish_variables |
                string unescape | string split \x1e
        end
        exit 0
    "#;
    let installed = inspect(command("fish", &["--no-config", "-c", read_plugins]))?;
    Ok(installed.is_some_and(|list| plugins(&desired) == plugins(&list)))
}

fn plugins(content: &str) -> HashSet<&str> {
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

fn rustup(
    plan: &mut HookPlan,
    toolchains: &[String],
    components: &[String],
    targets: &[String],
    default: Option<&str>,
) -> Result<()> {
    let bin = cargo_bin("rustup");
    let list = inspect(command(&bin, &["toolchain", "list"]))?;
    if list.is_none() {
        plan.command("install rustup", command("sh", &["-c", "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable --no-modify-path"]));
    }
    let list = list.as_deref().unwrap_or_default();
    let installed = |name: &str| {
        list.lines().find(|line| {
            let actual = line.split_whitespace().next().unwrap_or_default();
            actual == name
                || actual
                    .strip_prefix(name)
                    .and_then(|s| s.strip_prefix('-'))
                    .is_some_and(|suffix| suffix.starts_with(char::is_alphabetic))
        })
    };
    for toolchain in toolchains {
        let present = installed(toolchain).is_some();
        if !present {
            plan.command(
                format!("rustup install {toolchain}"),
                command(&bin, &["toolchain", "install", toolchain]),
            );
        }
        for (kind, requested) in [("component", components), ("target", targets)] {
            if requested.is_empty() {
                continue;
            }
            let current = if present {
                inspect(command(
                    &bin,
                    &[kind, "list", "--installed", "--toolchain", toolchain],
                ))?
                .unwrap_or_default()
            } else {
                String::new()
            };
            let missing: Vec<_> = requested
                .iter()
                .filter(|item| {
                    !current.lines().any(|line| {
                        line == item.as_str()
                            || (kind == "component"
                                && line
                                    .strip_prefix(item.as_str())
                                    .is_some_and(|s| s.starts_with('-')))
                    })
                })
                .collect();
            if !missing.is_empty() {
                let mut add = command(&bin, &[kind, "add", "--toolchain", toolchain]);
                add.args(&missing);
                let names = missing
                    .into_iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                plan.command(format!("rustup {toolchain} {kind}: {names}"), add);
            }
        }
    }
    if let Some(name) = default
        && !installed(name).is_some_and(|line| line.contains("default"))
    {
        plan.command(
            format!("rustup default {name}"),
            command(bin, &["default", name]),
        );
    }
    Ok(())
}

pub(super) struct Python {
    version: String,
    links: Vec<PathBuf>,
}

fn correct_link(path: &Path, expected: &Path) -> bool {
    fs::read_link(path).is_ok_and(|dest| crate::linker::points_to(path, &dest, expected))
}

impl Python {
    fn find(&self) -> Result<Option<PathBuf>> {
        let result = command(
            "uv",
            &[
                "python",
                "find",
                "--managed-python",
                "--no-project",
                "--no-python-downloads",
                &self.version,
            ],
        )
        .output();
        match result {
            Ok(output) if output.status.success() => {
                let path = PathBuf::from(String::from_utf8(output.stdout)?.trim());
                ensure!(
                    path.is_absolute() && path.is_file(),
                    "uv returned an invalid interpreter path"
                );
                Ok(Some(path))
            }
            Ok(_) => Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub(super) fn apply(self, verbose: bool) -> Result<()> {
        let bin = match self.find()? {
            Some(path) => path,
            None => {
                run(
                    &mut command("uv", &["python", "install", &self.version]),
                    verbose,
                )?;
                self.find()?
                    .context("uv did not install the requested interpreter")?
            }
        };
        for link in self.links {
            if correct_link(&link, &bin) {
                continue;
            }
            if link.is_symlink() {
                fs::remove_file(&link)?;
            } else {
                ensure!(
                    !link.try_exists()?,
                    "Refusing to overwrite {}",
                    link.display()
                );
            }
            if let Some(parent) = link.parent() {
                fs::create_dir_all(parent)?;
            }
            std::os::unix::fs::symlink(&bin, link)?;
        }
        Ok(())
    }
}

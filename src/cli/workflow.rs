use super::{ApplyOptions, Cli};
use crate::config::Config;
use crate::expand::{expand_path, expand_path_str};
use crate::hooks::{HookInputs, HookPlan, Selection};
use crate::linker::{ApplyToAllChoice, Link};
use crate::state::State;
use anyhow::{Context, Result, ensure};
use dialoguer::Confirm;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use tempfile::NamedTempFile;

impl Cli {
    pub(super) fn run_sync(&self, options: &ApplyOptions) -> Result<()> {
        let config = self
            .find_config()?
            .canonicalize()
            .context("Cannot locate config to sync")?;
        let dir = config.parent().context("Invalid config directory")?;
        if self.dry_run || self.offline {
            println!("Skipping Git pull. Planning from the local checkout.");
        } else {
            let git = |args: &[&str]| -> Result<String> {
                let output = Command::new("git").current_dir(dir).args(args).output()?;
                ensure!(
                    output.status.success(),
                    "git {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                Ok(String::from_utf8(output.stdout)?.trim().to_owned())
            };
            let file = config
                .file_name()
                .and_then(|name| name.to_str())
                .context("Invalid config filename")?;
            git(&["ls-files", "--error-unmatch", "--", file])
                .context("Sync requires a config tracked by Git")?;
            ensure!(
                git(&["status", "--porcelain"])?.is_empty(),
                "Local changes in {}. Commit or stash them before sync, or run mimic apply to use them as-is.",
                dir.display()
            );
            if let Some(branch) = &self.branch {
                ensure!(
                    git(&["branch", "--show-current"])? == *branch,
                    "Checkout is not on branch '{branch}'"
                );
            }
            println!("Syncing {}", dir.display());
            println!("{}", git(&["pull", "--ff-only"])?);
            ensure!(
                config.is_file(),
                "The updated checkout no longer contains {}",
                config.display()
            );
        }
        self.apply_from(&config, options)
    }

    pub(super) fn run_tasks(&self, name: Option<&str>) -> Result<()> {
        let (config, key) = self.resolve_config_and_host()?;
        let host = Self::build_host_context(&config, &key);
        let path = self.get_state_path();
        let mut state = State::load(&path).context("Failed to load state")?;
        let selection = name.map_or(Selection::Update, Selection::Named);
        let plan = HookPlan::build(
            &config.hooks,
            &host,
            &state,
            selection,
            HookInputs::default(),
        )?;
        if plan.is_empty() {
            println!("No update hooks configured.");
            return Ok(());
        }
        plan.preview();
        if self.dry_run || !self.confirm("Run these tasks?")? {
            return Ok(());
        }
        if plan.execute(&mut state, self.verbose)? {
            state.save(&path)?;
        }
        Ok(())
    }

    fn confirm(&self, prompt: &str) -> Result<bool> {
        Ok(self.yes
            || Confirm::new()
                .with_prompt(prompt)
                .default(false)
                .interact()?)
    }

    /// Add one regular file. Never apply unrelated declarations, upgrades or hooks.
    pub(super) fn run_adopt(&self, target: &Path, source: Option<&Path>) -> Result<()> {
        let manifest = self.find_config()?.canonicalize()?;
        let repo = manifest.parent().context("Invalid config path")?;
        let target = expand_path(target)?;
        ensure!(
            target.symlink_metadata()?.is_file(),
            "Adopt expects a regular file"
        );
        let target = target.canonicalize()?;
        let home = home::home_dir()
            .context("Cannot locate home")?
            .canonicalize()?;
        let relative = target
            .strip_prefix(&home)
            .context("The file must be inside your home directory")?;
        ensure!(
            !target.starts_with(repo),
            "File is already inside the config repository"
        );
        let source = source
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new("dotfiles").join(relative));
        ensure!(
            source
                .components()
                .all(|c| matches!(c, Component::Normal(name) if name != ".git")),
            "--source must be a relative path inside the repository"
        );
        let source_name = source.to_str().context("Invalid source path")?;
        let target_name = format!("~/{}", relative.to_str().context("Invalid target path")?);
        ensure!(
            !source_name.starts_with('~')
                && !source_name.contains('$')
                && !target_name.contains('$')
                && !source_name.ends_with(".tmpl")
                && !source_name.ends_with(".hbs"),
            "Choose a literal, non-template path"
        );
        let destination = repo.join(&source);
        for ancestor in destination.ancestors().take_while(|p| *p != repo) {
            ensure!(
                !ancestor.is_symlink(),
                "Refusing to adopt through symlink {}",
                ancestor.display()
            );
        }
        ensure!(
            !destination.try_exists()?,
            "Source already exists: {}",
            destination.display()
        );
        let config = self.load_config(&manifest)?;
        for existing in config
            .dotfiles
            .iter()
            .chain(config.hosts.values().flat_map(|h| &h.dotfiles))
        {
            let path = expand_path_str(&existing.target)?;
            ensure!(
                path != target && path.canonicalize().ok().as_ref() != Some(&target),
                "Target already declared: {target_name}"
            );
        }
        let state_path = self.get_state_path();
        let mut state = State::load(&state_path)?;
        ensure!(
            !state
                .dotfiles
                .iter()
                .any(|d| Path::new(&d.target) == target),
            "Target already tracked: {target_name}"
        );
        let original = fs::read_to_string(&manifest)?;
        let text = format!(
            "{original}\n[[dotfiles]]\nsource = {}\ntarget = {}\n",
            toml::Value::String(source_name.to_owned()),
            toml::Value::String(target_name.clone())
        );
        text.parse::<Config>()
            .context("Cannot append a dotfile to this manifest")?;
        println!(
            "Adopt {target_name} → {source_name} in {}",
            manifest.display()
        );
        if self.dry_run
            || !self.confirm("Copy into the repository, back up the original and link it?")?
        {
            return Ok(());
        }
        let mut updated = NamedTempFile::new_in(repo)?;
        updated.write_all(text.as_bytes())?;
        updated
            .as_file()
            .set_permissions(manifest.metadata()?.permissions())?;
        updated.as_file().sync_all()?;
        let parent = destination.parent().context("Missing source directory")?;
        fs::create_dir_all(parent)?;
        let copy = NamedTempFile::new_in(parent)?;
        fs::copy(&target, copy.path())?;
        copy.as_file().sync_all()?;
        ensure!(
            fs::read_to_string(&manifest)? == original,
            "Config changed while adopting"
        );
        copy.persist_noclobber(&destination)?;
        if let Err(error) = updated.persist(&manifest) {
            return Err(error.error).with_context(|| {
                format!(
                    "Could not save manifest. Original file is unchanged, copy remains at {}",
                    destination.display()
                )
            });
        }
        let link = Link {
            source: destination,
            target,
            rendered: None,
        };
        if let Some(entry) = link.apply(None, &mut Some(ApplyToAllChoice::Backup), None)? {
            state.add_dotfile(entry);
            state.save(state_path)?;
        }
        Ok(())
    }
}

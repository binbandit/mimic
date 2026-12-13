//! Plan once for both diff and apply. Only execution may mutate the machine.
use super::{ApplyOptions, ApplySection, Cli};
use crate::config::{Config, should_apply_for_roles};
use crate::diff::{Change, DotfileCheck, PackageCheck, PackageInventory, ResourceType};
use crate::hooks::{Hook, HookInputs, HookPlan, Selection};
use crate::installer::PackageKind;
use crate::linker::ApplyToAllChoice;
use crate::mise::MiseConfig;
use crate::state::{DotfileState, State, TrackedPackages};
use crate::template::{HostContext, TemplateRenderer};
use anyhow::{Context, Result};
use colored::Colorize;
use dialoguer::Confirm;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct Dotfiles {
    pub checks: Vec<DotfileCheck>,
    pub orphans: Vec<DotfileState>,
    conflicts: BTreeSet<PathBuf>,
    current_entries: usize,
}

impl Dotfiles {
    pub fn inspect(
        config: &Config,
        host: &HostContext,
        renderer: &TemplateRenderer,
        state: &State,
    ) -> Result<Self> {
        let checks = config
            .dotfiles
            .iter()
            .filter(|d| should_apply_for_roles(&d.only_roles, &d.skip_roles, &host.roles))
            .map(|d| DotfileCheck::inspect(d, Some(renderer)))
            .collect::<Result<Vec<_>>>()?;
        let mut desired = HashMap::new();
        for check in &checks {
            let target = check.link.target.as_path();
            anyhow::ensure!(
                desired.insert(target, check).is_none(),
                "Multiple dotfiles manage {}",
                target.display()
            );
        }
        let mut conflicts = BTreeSet::new();
        let mut orphans = Vec::new();
        let mut current_entries = 0;
        for entry in &state.dotfiles {
            let target = Path::new(&entry.target);
            let Some(check) = desired.get(target) else {
                orphans.push(entry.clone());
                continue;
            };
            if check.current() {
                if check.link.source == Path::new(&entry.source)
                    && check.link.rendered.as_deref()
                        == entry.rendered_path.as_deref().map(Path::new)
                {
                    current_entries += 1;
                }
            } else if (target.try_exists()? || target.is_symlink()) && !entry.manages(target) {
                conflicts.insert(target.to_path_buf());
            }
        }
        Ok(Self {
            checks,
            orphans,
            conflicts,
            current_entries,
        })
    }

    pub(super) fn hook_inputs(&self, hooks: &[Hook], generated_mise: bool) -> Result<HookInputs> {
        let changing = |path: PathBuf| {
            self.checks
                .iter()
                .any(|c| c.link.target == path && !c.current())
        };
        Ok(HookInputs {
            mise: generated_mise
                || (hooks.iter().any(|h| matches!(h, Hook::Mise { .. }))
                    && changing(MiseConfig::default_path()?)),
            fish_plugins: hooks.iter().any(|h| matches!(h, Hook::Fisher { .. }))
                && changing(crate::hooks::fish_plugins_path()?),
        })
    }
}

struct Plan<'a> {
    dotfiles: Dotfiles,
    packages: Vec<PackageCheck<'a>>,
    mise: Option<MiseConfig>,
    hooks: HookPlan,
    renderer: TemplateRenderer<'a>,
}

impl<'a> Plan<'a> {
    fn build(
        config: &'a mut Config,
        host: &'a HostContext,
        state: &State,
        only: &[ApplySection],
        skip: &[ApplySection],
    ) -> Result<Self> {
        let enabled =
            |section| (only.is_empty() || only.contains(&section)) && !skip.contains(&section);
        let renderer = TemplateRenderer::new(&config.variables, host);
        let dotfiles = if enabled(ApplySection::Dotfiles) {
            Dotfiles::inspect(config, host, &renderer, state)?
        } else {
            Dotfiles::default()
        };
        if !config.mise.tools.is_empty()
            && (enabled(ApplySection::Mise) || enabled(ApplySection::Dotfiles))
        {
            let path = MiseConfig::default_path()?;
            for d in &config.dotfiles {
                if should_apply_for_roles(&d.only_roles, &d.skip_roles, &host.roles) {
                    anyhow::ensure!(
                        crate::expand::expand_path_str(&d.target)? != path,
                        "Declare the mise config as either a dotfile or [mise.tools]"
                    );
                }
            }
        }
        let mise = if enabled(ApplySection::Mise) {
            crate::mise::pending(config)?
        } else {
            None
        };
        let hooks = if enabled(ApplySection::Hooks) {
            config.hooks.as_slice()
        } else {
            &[]
        };
        let inputs = dotfiles.hook_inputs(hooks, mise.is_some())?;
        let inspect_hooks = || HookPlan::build(hooks, host, state, Selection::Apply, inputs);

        if enabled(ApplySection::Packages) {
            config.packages.normalize();
        }
        let packages = &config.packages;
        let has_packages = enabled(ApplySection::Packages)
            && (!packages.homebrew.is_empty() || !packages.zerobrew.is_empty());
        let inspect_packages = || PackageInventory::default().check(packages, Some(&host.roles));

        // Package and tool inventories are independent. Only execution has to be ordered.
        let (packages, hooks) = if !has_packages {
            (Vec::new(), inspect_hooks()?)
        } else if hooks.is_empty() {
            (inspect_packages()?, HookPlan::default())
        } else {
            std::thread::scope(|scope| -> Result<_> {
                let worker = scope.spawn(inspect_packages);
                let hooks = inspect_hooks()?;
                let packages = worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("Package inspection failed"))??;
                Ok((packages, hooks))
            })?
        };
        Ok(Self {
            dotfiles,
            packages,
            mise,
            hooks,
            renderer,
        })
    }

    fn has_preview(&self) -> bool {
        !self.dotfiles.checks.is_empty()
            || !self.dotfiles.orphans.is_empty()
            || !self.packages.is_empty()
            || self.mise.is_some()
            || !self.hooks.is_empty()
    }

    /// Installed resources still need recording the first time we see them.
    fn is_current(&self, state: &State) -> bool {
        if self.mise.is_some()
            || !self.hooks.is_empty()
            || !self.dotfiles.orphans.is_empty()
            || self.dotfiles.current_entries != self.dotfiles.checks.len()
        {
            return false;
        }
        if self.packages.is_empty() {
            return true;
        }
        let recorded: HashSet<_> = state
            .packages
            .iter()
            .map(|entry| (entry.name.as_str(), entry.manager.as_str()))
            .collect();
        self.packages
            .iter()
            .all(|p| p.installed && recorded.contains(&(p.name, p.kind.manager())))
    }

    fn print_changes(&self, summary: bool) {
        let (mut add, mut modify, mut remove) = (0, 0, 0);
        let mut print = |change: &Change| {
            println!("{}", change.format());
            match change {
                Change::Add { .. } => add += 1,
                Change::Modify { .. } => modify += 1,
                Change::Remove { .. } => remove += 1,
                Change::AlreadyCorrect { .. } => {}
            }
        };
        for check in &self.dotfiles.checks {
            print(&check.change());
        }
        for package in &self.packages {
            print(&package.change());
        }
        for orphan in &self.dotfiles.orphans {
            print(&Change::Remove {
                resource_type: ResourceType::Dotfile,
                description: orphan.target.clone(),
                reason: "removed from config".into(),
            });
        }
        if self.mise.is_some() {
            println!("  Write mise config");
        }
        self.hooks.preview();
        for target in &self.dotfiles.conflicts {
            println!(
                "  {} {} was replaced locally",
                "⚠".yellow(),
                target.display()
            );
        }
        if summary && add + modify + remove > 0 {
            println!(
                "\n{} {} to add, {} to modify, {} to remove",
                "Summary:".bold(),
                add.to_string().green(),
                modify.to_string().yellow(),
                remove.to_string().red()
            );
        }
    }
}

impl Cli {
    pub(super) fn run_diff(&self) -> Result<()> {
        let (mut config, name) = self.resolve_config_and_host()?;
        let host = Self::build_host_context(&config, &name);
        let state = State::load(self.get_state_path()).context("Failed to load state")?;
        let plan = Plan::build(&mut config, &host, &state, &[], &[])?;
        if plan.has_preview() {
            println!("{}", "Changes:".bold());
            plan.print_changes(true);
        } else {
            println!("{}", "No changes detected.".bright_black());
        }
        Ok(())
    }

    pub(super) fn run_apply(&self, options: &ApplyOptions) -> Result<()> {
        self.apply_from(&self.find_config()?, options)
    }

    pub(super) fn apply_from(&self, manifest: &Path, options: &ApplyOptions) -> Result<()> {
        let (mut config, name) = self.resolve_config_at(manifest)?;
        let host = Self::build_host_context(&config, &name);
        let path = self.get_state_path();
        let mut state = State::load(&path)
            .with_context(|| format!("Failed to load state: {}", path.display()))?;
        let plan = Plan::build(&mut config, &host, &state, &options.only, &options.skip)?;
        if !self.dry_run && state.active_host == name && plan.is_current(&state) {
            if self.verbose {
                plan.print_changes(true);
            }
            println!("{}", "✓ Configuration is in sync.".green());
            return Ok(());
        }
        if !plan.has_preview() {
            println!("{}", "No changes to apply.".bright_black());
            return Ok(());
        }
        println!("{}", "Changes to apply:".bold());
        plan.print_changes(false);
        if self.dry_run {
            println!("\n{}", "Dry-run mode: No changes were made.".yellow());
            return Ok(());
        }
        if !options.replace && !plan.dotfiles.conflicts.is_empty() {
            anyhow::bail!(
                "Local replacements left untouched. Review the diff, then pass --replace to back up and replace them."
            );
        }
        if !self.yes
            && !Confirm::new()
                .with_prompt("Apply these changes?")
                .default(false)
                .interact()?
        {
            println!("{}", "Aborted.".yellow());
            return Ok(());
        }

        println!("\n{}", "Applying changes...".bold());
        let host_changed = state.active_host != name;
        state.active_host = name;
        let changed = match self.execute_plan(plan, &mut state, options.replace) {
            Ok(changed) => changed,
            Err(error) => {
                // A failed prompt or hook must not lose completed work.
                if let Err(e) = state.save(&path) {
                    eprintln!("{} Failed to save state: {}", "Warning:".yellow(), e);
                }
                return Err(error);
            }
        };
        let save = changed || host_changed || !path.try_exists()?;
        if save {
            state.save(&path).context("Failed to save state")?;
        }
        println!(
            "\n{}",
            "✓ Successfully applied configuration".green().bold()
        );
        if save {
            println!("  {}: {}", "State saved to".bright_black(), path.display());
        }
        Ok(())
    }

    /// Returns whether execution changed the persisted state.
    fn execute_plan(&self, plan: Plan, state: &mut State, replace: bool) -> Result<bool> {
        let mut changed = self.apply_links(plan.dotfiles, &plan.renderer, state, replace)?;
        changed |= self.apply_packages(&plan.packages, state)?;

        if let Some(mise) = plan.mise {
            mise.write_default()
                .context("Failed to write mise config")?;
        }
        changed |= plan.hooks.execute(state, self.verbose)?;
        Ok(changed)
    }

    fn continue_after(&self, error: anyhow::Error, prompt: &str) -> Result<()> {
        if self.yes
            || Confirm::new()
                .with_prompt(prompt)
                .default(true)
                .interact()?
        {
            Ok(())
        } else {
            Err(error)
        }
    }

    fn apply_links(
        &self,
        dotfiles: Dotfiles,
        renderer: &TemplateRenderer,
        state: &mut State,
        replace: bool,
    ) -> Result<bool> {
        let cleaned = !dotfiles.orphans.is_empty() && self.cleanup_orphans(&dotfiles, state)?;
        let mut failures = 0;
        let mut choice = self.yes.then_some(ApplyToAllChoice::Backup);
        if dotfiles.checks.is_empty() {
            return Ok(cleaned);
        }
        let mut tracked = state.track_dotfiles();
        for check in dotfiles.checks {
            let link = &check.link;
            if self.verbose {
                println!(
                    "  {} {} → {}",
                    "Linking:".bright_black(),
                    link.source.display(),
                    link.target.display()
                );
            }
            let mut backup = Some(ApplyToAllChoice::Backup);
            let (resolution, previous) = if replace && dotfiles.conflicts.contains(&link.target) {
                (&mut backup, None)
            } else {
                (&mut choice, tracked.get(&link.target))
            };
            match check.apply(renderer, resolution, previous) {
                Ok(Some(entry)) => {
                    tracked.record(entry);
                    println!("  {} {}", "✓".green(), link.target.display());
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("  {} {} - {}", "✗".red(), link.target.display(), e);
                    // A missing optional source has historically been a warning.
                    if link.source.try_exists()? {
                        failures += 1;
                    }
                    self.continue_after(e, "Continue with remaining dotfiles?")?;
                }
            }
        }
        anyhow::ensure!(failures == 0, "Failed to apply {failures} dotfile(s)");
        Ok(cleaned || tracked.changed)
    }

    fn apply_packages(&self, packages: &[PackageCheck], state: &mut State) -> Result<bool> {
        if packages.is_empty() {
            return Ok(false);
        }
        let mut tracked = TrackedPackages::new(state);
        let mut failures = 0;
        for kind in [
            PackageKind::Formula,
            PackageKind::Cask,
            PackageKind::Zerobrew,
        ] {
            let mut missing = Vec::new();
            for package in packages.iter().filter(|p| p.kind == kind) {
                if package.installed {
                    tracked.record(kind.manager(), package.name);
                    println!("  {} {}: {}", "✓".green(), kind.label(), package.name);
                } else {
                    missing.push(package.name);
                }
            }
            // Casks may prompt individually. Both formula managers support batches.
            let batch_size = if kind == PackageKind::Cask {
                1
            } else {
                missing.len().max(1)
            };
            for batch in missing.chunks(batch_size) {
                if self.verbose {
                    println!(
                        "  {} {}: {}",
                        "Installing:".bright_black(),
                        kind.label(),
                        batch.join(", ")
                    );
                }
                match kind.install_missing(batch, &mut tracked) {
                    Ok(()) => {
                        for name in batch {
                            println!("  {} {}: {}", "✓".green(), kind.label(), name);
                        }
                    }
                    Err(e) => {
                        eprintln!("  {} {} - {}", "✗".red(), kind.label(), e);
                        failures += 1;
                        self.continue_after(e, "Continue with remaining packages?")?;
                    }
                }
            }
        }
        anyhow::ensure!(failures == 0, "{failures} package install(s) failed");
        Ok(tracked.changed)
    }

    fn cleanup_orphans(&self, dotfiles: &Dotfiles, state: &mut State) -> Result<bool> {
        let mut removed = HashSet::new();
        let mut rendered = HashSet::new();
        for orphan in &dotfiles.orphans {
            let target = Path::new(&orphan.target);
            if target.exists() || target.is_symlink() {
                if !orphan.manages(target) {
                    println!(
                        "  {} Untracking {}: not a mimic-managed symlink (left in place)",
                        "⚠".yellow(),
                        target.display()
                    );
                    removed.insert(orphan.target.as_str());
                    continue;
                }
                if let Err(e) = std::fs::remove_file(target) {
                    eprintln!(
                        "  {} Failed to remove orphaned symlink {}: {}",
                        "✗".red(),
                        target.display(),
                        e
                    );
                    continue;
                }
                println!(
                    "  {} Removed orphaned symlink: {}",
                    "✓".green(),
                    target.display()
                );
            }
            if let Some(backup) = orphan.backup_path.as_deref().map(Path::new)
                && (backup.exists() || backup.is_symlink())
            {
                if let Err(e) = std::fs::rename(backup, target) {
                    eprintln!(
                        "  {} Failed to restore backup for {}: {}",
                        "✗".red(),
                        target.display(),
                        e
                    );
                    continue;
                }
                println!("  {} Restored backup: {}", "✓".green(), target.display());
            }
            if let Some(path) = &orphan.rendered_path {
                rendered.insert(Path::new(path));
            }
            removed.insert(orphan.target.as_str());
        }
        if !removed.is_empty() {
            state
                .dotfiles
                .retain(|d| !removed.contains(d.target.as_str()));
            state.applied_at = chrono::Utc::now();
        }

        // A template may also be used by another target, including a new one.
        for entry in &state.dotfiles {
            if let Some(path) = &entry.rendered_path {
                rendered.remove(Path::new(path));
            }
        }
        for check in &dotfiles.checks {
            if let Some(path) = &check.link.rendered {
                rendered.remove(path.as_path());
            }
        }
        for path in rendered {
            if let Err(e) = std::fs::remove_file(path)
                && e.kind() != std::io::ErrorKind::NotFound
                && self.verbose
            {
                eprintln!(
                    "  {} Failed to remove rendered file {}: {}",
                    "⚠".yellow(),
                    path.display(),
                    e
                );
            }
        }
        anyhow::ensure!(
            removed.len() == dotfiles.orphans.len(),
            "Some orphaned links could not be cleaned up"
        );
        Ok(!removed.is_empty())
    }
}

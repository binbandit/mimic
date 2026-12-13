use super::{FailureMode, Hook, RunPolicy, run_hook_command, tools};
use crate::config::should_apply_for_roles;
use crate::expand::expand_path_str;
use crate::state::State;
use crate::template::HostContext;
use anyhow::{Context, Result, bail, ensure};
use colored::Colorize;
use std::collections::{HashSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::process::Command;

#[derive(Clone, Copy)]
pub(crate) enum Selection<'a> {
    Apply,
    Doctor,
    Update,
    Named(&'a str),
}

/// Files that will change before the planned tools get to run.
#[derive(Default, Clone, Copy)]
pub(crate) struct HookInputs {
    pub mise: bool,
    pub fish_plugins: bool,
}

#[derive(Default)]
pub(crate) struct HookPlan {
    steps: Vec<Step>,
}

struct Step {
    label: String,
    action: Action,
    stamp: Option<(String, String)>,
    optional: bool,
}

pub(super) enum Action {
    Command(Command),
    Python(tools::Python),
}

impl HookPlan {
    pub(crate) fn build(
        hooks: &[Hook],
        host: &HostContext,
        state: &State,
        selection: Selection,
        inputs: HookInputs,
    ) -> Result<Self> {
        let mut plan = Self::default();
        let mut tracked = HashSet::new();
        for hook in hooks {
            if !should_apply_for_roles(hook.only_roles(), hook.skip_roles(), &host.roles) {
                continue;
            }
            let Hook::Command {
                run,
                name,
                command,
                watch,
                on_failure,
                ..
            } = hook
            else {
                if matches!(selection, Selection::Apply | Selection::Doctor) {
                    tools::plan(hook, inputs, &mut plan)?;
                }
                continue;
            };
            ensure!(
                watch.is_empty() || *run == RunPolicy::OnChange,
                "Hook '{name}' needs run = \"on-change\" to use watch"
            );
            let selected = match selection {
                Selection::Named(requested) => requested == name,
                Selection::Doctor => false,
                Selection::Update => *run == RunPolicy::Update,
                Selection::Apply => matches!(
                    run,
                    RunPolicy::Always | RunPolicy::Once | RunPolicy::OnChange
                ),
            };
            if !selected {
                continue;
            }
            let stamp = match run {
                RunPolicy::Once | RunPolicy::OnChange => {
                    ensure!(tracked.insert(name), "Duplicate tracked hook name '{name}'");
                    let key = serde_json::to_string(&(&host.name, name))?;
                    let value = if *run == RunPolicy::Once {
                        "once".to_owned()
                    } else {
                        fingerprint(command, watch)
                            .with_context(|| format!("Cannot inspect inputs of hook '{name}'"))?
                    };
                    if matches!(selection, Selection::Apply)
                        && state.hook_runs.get(&key) == Some(&value)
                    {
                        continue;
                    }
                    Some((key, value))
                }
                _ => None,
            };
            let mut cmd = Command::new("sh");
            cmd.args(["-c", command]);
            plan.steps.push(Step {
                label: name.clone(),
                action: Action::Command(cmd),
                stamp,
                optional: *on_failure == FailureMode::Continue,
            });
        }
        if let Selection::Named(name) = selection {
            ensure!(
                !plan.steps.is_empty(),
                "No command hook named '{name}' for this host"
            );
            ensure!(
                plan.steps.len() == 1,
                "More than one command hook named '{name}' for this host"
            );
        }
        Ok(plan)
    }

    pub(super) fn push(&mut self, label: impl Into<String>, action: Action) {
        self.steps.push(Step {
            label: label.into(),
            action,
            stamp: None,
            optional: false,
        });
    }

    pub(super) fn command(&mut self, label: impl Into<String>, cmd: Command) {
        self.push(label, Action::Command(cmd));
    }

    pub(crate) fn labels(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().map(|s| s.label.as_str())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub(crate) fn preview(&self) {
        if !self.is_empty() {
            println!("  Run activation hooks:");
            for label in self.labels() {
                println!("    • {label}");
            }
        }
    }

    /// Store completions one at a time so a later failure cannot erase them.
    pub(crate) fn execute(self, state: &mut State, verbose: bool) -> Result<bool> {
        let mut changed = false;
        for step in self.steps {
            println!("  {} {}", "→".bright_cyan(), step.label);
            let result = match step.action {
                Action::Command(mut cmd) => run(&mut cmd, verbose),
                Action::Python(python) => python.apply(verbose),
            };
            if let Err(e) = result {
                if step.optional {
                    eprintln!(
                        "  {} {} failed (continuing): {e:#}",
                        "⚠".yellow(),
                        step.label
                    );
                    continue;
                }
                bail!("Hook '{}' failed: {e:#}", step.label);
            }
            if let Some((key, value)) = step.stamp {
                state.hook_runs.insert(key, value);
                changed = true;
            }
        }
        Ok(changed)
    }
}

pub(super) fn run(command: &mut Command, verbose: bool) -> Result<()> {
    let status = run_hook_command(command, verbose)?;
    ensure!(status.success(), "{status}");
    Ok(())
}

// A change detector, never an authorization decision. Only the digest is persisted.
fn fingerprint(command: &str, watch: &[String]) -> Result<String> {
    let mut hash = DefaultHasher::new();
    command.hash(&mut hash);
    for input in watch {
        let path = expand_path_str(input)?;
        path.hash(&mut hash);
        std::fs::read(&path)
            .with_context(|| format!("Cannot read {}", path.display()))?
            .hash(&mut hash);
    }
    Ok(format!("on-change:{:016x}", hash.finish()))
}

//! Translate the short forms once at the file boundary. Host overlays and
//! extended repositories use the same resource representation as the CLI.
use super::{Config, Dotfile, ExtendsRepo, HostConfig, MiseSection, Packages, SecretMetadata};
use crate::hooks::{FailureMode, Hook, RunPolicy};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Manifest {
    extends: Vec<ExtendsRepo>,
    hosts: HashMap<String, HostConfig>,
    #[serde(flatten)]
    resources: Resources,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Host {
    inherits: Option<String>,
    aliases: Vec<String>,
    roles: Vec<String>,
    #[serde(flatten)]
    resources: Resources,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Resources {
    variables: HashMap<String, String>,
    dotfiles: Vec<Dotfile>,
    packages: Packages,
    hooks: Vec<Hook>,
    secrets: HashMap<String, SecretMetadata>,
    mise: MiseSection,
    links: BTreeMap<String, String>,
    templates: BTreeMap<String, String>,
    rust: Option<Rust>,
    maintenance: Maintenance,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rust {
    toolchains: Vec<String>,
    #[serde(default)]
    components: Vec<String>,
    #[serde(default)]
    targets: Vec<String>,
    default: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Maintenance {
    brew: bool,
    mise: bool,
    fisher: bool,
}

impl Resources {
    fn expand(mut self) -> Self {
        for (template, entries) in [(false, self.links), (true, self.templates)] {
            self.dotfiles
                .extend(entries.into_iter().map(|(target, source)| Dotfile {
                    source,
                    target,
                    template,
                    only_roles: None,
                    skip_roles: None,
                }));
        }
        if let Some(rust) = self.rust.take() {
            self.hooks.insert(
                0,
                Hook::Rustup {
                    toolchains: rust.toolchains,
                    components: rust.components,
                    targets: rust.targets,
                    default: rust.default,
                    only_roles: None,
                    skip_roles: None,
                },
            );
        }
        let maintenance = &self.maintenance;
        for (enabled, name, command) in [
            (
                maintenance.brew,
                "brew",
                "brew update && brew upgrade && brew cleanup",
            ),
            (
                maintenance.mise,
                "mise-upgrade",
                "mise plugins update && mise upgrade",
            ),
            (
                maintenance.fisher,
                "fisher-update",
                "fish -c 'fisher update'",
            ),
        ] {
            if enabled {
                self.hooks.push(Hook::Command {
                    name: name.into(),
                    command: command.into(),
                    run: RunPolicy::Update,
                    watch: Vec::new(),
                    on_failure: FailureMode::Fail,
                    only_roles: None,
                    skip_roles: None,
                });
            }
        }
        Self {
            links: BTreeMap::new(),
            templates: BTreeMap::new(),
            ..self
        }
    }
}

impl From<Manifest> for Config {
    fn from(input: Manifest) -> Self {
        let r = input.resources.expand();
        Self {
            extends: input.extends,
            hosts: input.hosts,
            variables: r.variables,
            packages: r.packages,
            dotfiles: r.dotfiles,
            hooks: r.hooks,
            secrets: r.secrets,
            mise: r.mise,
        }
    }
}

impl From<Host> for HostConfig {
    fn from(input: Host) -> Self {
        let r = input.resources.expand();
        Self {
            inherits: input.inherits,
            aliases: input.aliases,
            roles: input.roles,
            variables: r.variables,
            packages: r.packages,
            dotfiles: r.dotfiles,
            hooks: r.hooks,
            secrets: r.secrets,
            mise: r.mise,
        }
    }
}
